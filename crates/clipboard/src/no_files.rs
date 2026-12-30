//! Stands in for `files` on Android, which offers no files. Nothing here ever has any.

use crate::wire::Entry;
use crate::{Error, Result};
use std::fs::File;
use std::path::PathBuf;

pub struct Listing {
    pub number: u32,
    pub entries: Vec<Entry>,
}

impl Listing {
    pub fn make(_number: u32, _copied: &[PathBuf]) -> Result<Self> {
        Err(Error::Gone)
    }

    pub fn open(&self, _index: u32, _offset: u64) -> Result<(File, u64)> {
        Err(Error::Gone)
    }

    pub fn is_last(&self, _index: u32) -> bool {
        false
    }

    pub fn is_whole(&self, _copied: &[PathBuf]) -> bool {
        false
    }
}
