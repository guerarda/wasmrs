use std::{error, fmt, result};

use crate::binary::module::Module;
use crate::binary::sections::code::CodeEntry;
use crate::binary::sections::element::ElementSegmentItems;
use crate::binary::sections::export::ExportDesc;
use crate::binary::types::{FuncIndex, FuncType};
use crate::instructions::Instruction;
use crate::validation::instructions::InstructionValidationError;
use crate::validation::{IndexValidationError, ValidationError, Validator, ValueType};

// Gather the indeices that have been declared for reference
fn collect_declared_function_refs(module: &Module) -> Vec<FuncIndex> {
    // Scan exports, element segments and global, table initializers
    let mut refs = vec![];

    if let Some(ref exportsec) = module.exports {
        for e in exportsec {
            if let ExportDesc::Func(idx) = e.desc {
                refs.push(idx);
            }
        }
    }
    if let Some(ref elemsec) = module.elements {
        for e in elemsec {
            match &e.items {
                ElementSegmentItems::Functions(items) => refs.extend(items.iter().copied()),
                ElementSegmentItems::Expressions(_, exprs) => {
                    refs.extend(exprs.iter().flat_map(|expr| expr.function_refs()))
                }
            }
        }
    }
    if let Some(ref tablesec) = module.tables {
        refs.extend(
            tablesec
                .iter()
                .filter_map(|t| t.expr.as_ref())
                .flat_map(|expr| expr.function_refs()),
        );
    }
    if let Some(ref globalsec) = module.globals {
        refs.extend(globalsec.iter().flat_map(|g| g.body.function_refs()));
    }

    refs
}

impl Validator {
    fn validate_function(
        &mut self,
        functype: &FuncType,
        entry: &CodeEntry,
        module: &Module,
        declared_refs: &[FuncIndex],
    ) -> result::Result<(), FunctionValidationError> {
        let end_types: Vec<ValueType> = functype.results.iter().map(ValueType::from).collect();
        self.push_ctrl(Instruction::Call(FuncIndex(0)), vec![], end_types);

        for (idx, inst) in entry.body.iter().enumerate() {
            self.validate_instruction(inst, functype, entry, module, declared_refs)
                .map_err(|e| FunctionValidationError::Instruction {
                    index: idx,
                    name: inst.name(),
                    kind: e,
                })?;
        }
        Ok(())
    }
}

pub(crate) fn validate(module: &Module) -> result::Result<(), ValidationError> {
    let funcsec = module.functions.as_deref().unwrap_or(&[]);
    let codesec = module.codes.as_deref().unwrap_or(&[]);

    if funcsec.len() != codesec.len() {
        return Err(ValidationError::FunctionCodeMismatch);
    }

    let declared_refs = collect_declared_function_refs(module);

    for (index, (type_idx, entry)) in funcsec.iter().zip(codesec).enumerate() {
        let functype = module
            .types
            .as_ref()
            .and_then(|t| t.get(type_idx.as_usize()))
            .ok_or_else(|| ValidationError::Function {
                index: index + module.imported_func_count(),
                source: FunctionValidationError::UnknownType(IndexValidationError::ty(
                    *type_idx,
                    module.type_count(),
                )),
            })?;
        Validator::default()
            .validate_function(functype, entry, module, &declared_refs)
            .map_err(|e| ValidationError::Function {
                index: index + module.imported_func_count(),
                source: e,
            })?
    }
    Ok(())
}

/// Function Validation Error
#[derive(Debug)]
#[non_exhaustive]
pub enum FunctionValidationError {
    Instruction {
        index: usize,
        name: &'static str,
        kind: InstructionValidationError,
    },
    UnknownType(IndexValidationError),
}

impl error::Error for FunctionValidationError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match &self {
            Self::Instruction {
                index: _,
                name: _,
                kind,
            } => Some(kind),
            Self::UnknownType(e) => Some(e),
        }
    }
}

impl fmt::Display for FunctionValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self {
            Self::Instruction { index, name, .. } => {
                write!(f, "validating instruction {index} ({name})")
            }
            Self::UnknownType(_) => write!(f, "function type refers to an invalid type index"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary::module::decode_bytes;
    use crate::validation::validate_module;

    #[test]
    fn test_ref_func_undeclared() -> anyhow::Result<()> {
        // Function 0 exists, but is not declared for reference use.
        let wat = r#"
            (module
                (func $f
                    ref.func $f
                    drop))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error for undeclared function reference, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_ref_func_declared() -> anyhow::Result<()> {
        let wat = r#"
            (module
                (elem declare func $f)
                (func $f
                    ref.func $f
                    drop))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        validate_module(&m)?;
        Ok(())
    }

    #[test]
    fn test_ref_func_declared_by_global_initializer() -> anyhow::Result<()> {
        // The global initializer is the only declaration of the reference.
        let wat = r#"
            (module
                (global funcref (ref.func $f))
                (func $f
                    ref.func $f
                    drop))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        validate_module(&m)?;
        Ok(())
    }

    #[test]
    fn test_ref_func_declared_by_table_initializer() -> anyhow::Result<()> {
        // The table initializer is the only declaration of the reference.
        let wat = r#"
            (module
                (table 1 funcref (ref.func $f))
                (func $f
                    ref.func $f
                    drop))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        validate_module(&m)?;
        Ok(())
    }

    #[test]
    fn test_function_error_index_includes_imports() -> anyhow::Result<()> {
        // The invalid function is at position 1 in the function section and
        // uses type 2, but its index in the function index space is 3.
        let wat = r#"
            (module
                (type (func))
                (type (func (param i32)))
                (type (func (result i32)))
                (import "env" "f0" (func (type 0)))
                (import "env" "f1" (func (type 0)))
                (func (type 1))
                (func (type 2)))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            matches!(result, Err(ValidationError::Function { index: 3, .. })),
            "expected function error at index 3, got: {:?}",
            result
        );
        Ok(())
    }
}
