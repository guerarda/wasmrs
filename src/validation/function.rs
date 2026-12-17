use std::{error, fmt, result};

use crate::binary::module::Module;
use crate::binary::sections::code::CodeEntry;
use crate::binary::types::{FuncIndex, FuncType};
use crate::instructions::Instruction;
use crate::limits::MAX_WASM_FUNCTION_LOCALS;
use crate::validation::instructions::InstructionValidationError;
use crate::validation::{Context, IndexValidationError, OperandType, ValidationError, Validator};

impl Validator {
    fn validate_function(
        &mut self,
        functype: &FuncType,
        entry: &CodeEntry,
        module: &Module,
        ctx: &Context,
    ) -> result::Result<(), FunctionValidationError> {
        let end_types: Vec<OperandType> = functype.results.iter().map(OperandType::from).collect();
        self.push_ctrl(Instruction::Call(FuncIndex(0)), vec![], end_types);

        let local_count: u64 = functype.params.len() as u64
            + entry.locals.iter().map(|l| u64::from(l.count)).sum::<u64>();
        if local_count > u64::from(MAX_WASM_FUNCTION_LOCALS) {
            return Err(FunctionValidationError::TooManyLocals {
                count: local_count,
                limit: MAX_WASM_FUNCTION_LOCALS,
            });
        }

        for (idx, inst) in entry.body.iter().enumerate() {
            self.validate_instruction(inst, functype, entry, module, ctx)
                .map_err(|e| FunctionValidationError::Instruction {
                    index: idx,
                    name: inst.name(),
                    kind: e,
                })?;
        }
        Ok(())
    }
}

pub(crate) fn validate(ctx: &Context, module: &Module) -> result::Result<(), ValidationError> {
    if module.functions.len() != module.codes.len() {
        return Err(ValidationError::FunctionCodeMismatch);
    }

    for (index, (type_idx, entry)) in module.functions.iter().zip(&module.codes).enumerate() {
        let functype = ctx
            .type_at(*type_idx)
            .map_err(|e| ValidationError::Function {
                index: index + ctx.imported_funcs_count,
                source: FunctionValidationError::UnknownType(e),
            })?;

        Validator::default()
            .validate_function(functype, entry, module, ctx)
            .map_err(|e| ValidationError::Function {
                index: index + ctx.imported_funcs_count,
                source: e,
            })?;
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
    TooManyLocals {
        count: u64,
        limit: u32,
    },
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
            Self::TooManyLocals { .. } => None,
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
            Self::TooManyLocals { count, limit } => {
                write!(f, "too many locals, {count} but max allowed is {limit}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary::module::decode_bytes;
    use crate::limits::MAX_WASM_FUNCTION_LOCALS;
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
    fn test_too_many_locals_with_params() -> anyhow::Result<()> {
        // 1 param + MAX_WASM_FUNCTION_LOCALS declared locals exceeds the limit.
        let locals = " i32".repeat(MAX_WASM_FUNCTION_LOCALS as usize);
        let wat = format!("(module (func (param i32) (local{locals})))");
        let bytes = wat::parse_str(&wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error for too many locals, got: {:?}",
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
    fn test_ref_func_imported() -> anyhow::Result<()> {
        // $i1 is function index 1, past the single defined function.
        let wat = r#"
            (module
                (import "e" "i0" (func $i0))
                (import "e" "i1" (func $i1))
                (elem declare func $i1)
                (func
                    ref.func $i1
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
