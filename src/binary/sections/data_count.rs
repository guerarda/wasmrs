use std::result;

use crate::binary::reader::Reader;
use crate::binary::sections::{SectionError, SectionErrorKind, SectionInfo};

/// Data Count Section
#[derive(Debug)]
pub struct DataCountSection(pub u32);

pub fn decode_data_count_section(
    reader: &mut Reader,
    info: SectionInfo,
) -> result::Result<DataCountSection, SectionError> {
    let count: u32 = reader.read().map_err(|e| SectionError {
        kind: Box::new(SectionErrorKind::DataCountSection(e)),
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

    Ok(DataCountSection(count))
}
