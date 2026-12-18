// SPDX-License-Identifier: GPL-2.0-or-later
//! The job's dates as the engine computed them: the backend writes them
//! as they come, so a job gives the same PDF on every run.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobClock {
    /// `D:YYYYMMDDHHmmSS` with its zone, as pdfTeX's /CreationDate.
    pub pdftex_date: String,
    /// The same instant as xdvipdfmx writes /CreationDate.
    pub xdvipdfmx_date: String,
    /// The XDV preamble comment, ` XeTeX output YYYY.MM.DD:HHMM`.
    pub xetex_comment: String,
}

impl Default for JobClock {
    /// tex.web's fix_date_and_time: noon on 4 July 1776, UTC; what a job
    /// without document state (RENDER mode 1) writes.
    fn default() -> Self {
        Self {
            pdftex_date: "D:17760704120000Z".to_owned(),
            xdvipdfmx_date: "D:17760704120000Z".to_owned(),
            xetex_comment: " XeTeX output 1776.07.04:1200".to_owned(),
        }
    }
}

impl JobClock {
    pub fn pdftex_date(&self) -> String {
        self.pdftex_date.clone()
    }

    pub fn xdvipdfmx_date(&self) -> String {
        self.xdvipdfmx_date.clone()
    }

    pub fn dvi_comment(&self, engine: &str) -> String {
        debug_assert_eq!(engine, "XeTeX");
        self.xetex_comment.clone()
    }
}
