// SPDX-License-Identifier: GPL-2.0-or-later
//! `novatex-pdf`: NovaTeX's PDF backend.
//!
//!     novatex-pdf --serve              NTPF on stdin, replies on stdout
//!     novatex-pdf job.ntpf -o out.pdf  an NTPF stream recorded to a file
//!     novatex-pdf job.xdv -o out.pdf   an XDV file (fonts via kpsewhich)

use std::io::{self, BufReader, BufWriter, Read};
use std::process::ExitCode;

use novatex_pdf_backend::{server, wire};

fn usage() -> ExitCode {
    eprintln!("usage: novatex-pdf --serve | novatex-pdf <in.ntpf|in.xdv> -o <out.pdf>");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--version") {
        println!("novatex-pdf {} (NTPF {}.{})", env!("CARGO_PKG_VERSION"), wire::MAJOR, wire::MINOR);
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("--serve") {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut input = BufReader::with_capacity(1 << 20, stdin.lock());
        let mut output = BufWriter::new(stdout.lock());
        return match server::serve(&mut input, &mut output) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("novatex-pdf: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let (input, output) = match args.as_slice() {
        [input, flag, output] if flag == "-o" => (input, output),
        _ => return usage(),
    };
    let mut bytes = Vec::new();
    if let Err(error) = std::fs::File::open(input).and_then(|mut file| file.read_to_end(&mut bytes)) {
        eprintln!("novatex-pdf: {input}: {error}");
        return ExitCode::FAILURE;
    }
    let pdf = if bytes.starts_with(&[247, 7]) {
        novatex_pdf_backend::xdv_cli::xdv_file_to_pdf(&bytes)
    } else {
        render_recorded(&bytes)
    };
    match pdf {
        Ok(pdf) => match std::fs::write(output, pdf) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("novatex-pdf: {output}: {error}");
                ExitCode::FAILURE
            }
        },
        Err(message) => {
            eprintln!("novatex-pdf: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Replays a recorded NTPF stream; the last RENDER's PDF is the result.
fn render_recorded(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut input = bytes;
    let mut server = server::Server::new();
    let mut last = None;
    while let Some((kind, payload)) = wire::read_message(&mut input).map_err(|error| error.to_string())? {
        match server.handle(kind, payload) {
            server::Step::Continue => {}
            server::Step::Quit => break,
            server::Step::Reply(wire::DONE, payload) => {
                let mut r = wire::Reader::new(&payload);
                if r.u8().map_err(|e| e.0)? == 0 {
                    last = Some(r.bytes().map_err(|e| e.0)?.to_vec());
                }
            }
            server::Step::Reply(wire::ERROR, payload) => {
                let mut r = wire::Reader::new(&payload);
                let code = r.u8().map_err(|e| e.0)?;
                let mut fields = Vec::new();
                for _ in 0..r.count().map_err(|e| e.0)? {
                    fields.push(r.str().map_err(|e| e.0)?.to_owned());
                }
                return Err(format!("error {code}: {}", fields.join(": ")));
            }
            server::Step::Reply(..) => {}
        }
    }
    last.ok_or_else(|| "the stream has no RENDER".to_owned())
}
