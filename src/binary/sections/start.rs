use std::result;

use crate::binary::reader::Reader;
use crate::binary::sections::{SectionError, SectionErrorKind, SectionInfo};
use crate::binary::types::FuncIndex;

/// Start Section
#[derive(Debug, Copy, Clone)]
pub struct StartSection(pub FuncIndex);

pub fn decode_start_section(
    reader: &mut Reader,
    info: SectionInfo,
) -> result::Result<StartSection, SectionError> {
    let count: u32 = reader.read().map_err(|e| SectionError {
        kind: Box::new(SectionErrorKind::StartSection(e)),
        info,
        idx: None,
    })?;

    if !reader.is_exhausted() {
        return Err(SectionError {
            kind: Box::new(SectionErrorKind::SectionSizeMismatch {
                end: reader.position() as usize,
                expected: info.end as usize,
            }),
            info,
            idx: None,
        });
    }

    Ok(StartSection(FuncIndex(count)))
}
