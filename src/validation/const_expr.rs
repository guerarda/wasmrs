use std::{error, fmt, result};

use crate::binary::types::ConstExpression;
use crate::instructions::Instruction;
use crate::validation::instructions::InstructionValidationError;
use crate::validation::{Context, IndexValidationError, OperandType};
use crate::{MutabilityFlag, RefType};

/// Validates that `expr` is constant and evaluates to the expected type. Also
/// enforces that global.get instructions only refer to allowed globals
/// Imported, immutable globals onlyand imported only for Tables.
pub(super) fn validate(
    ctx: &Context,
    expr: &ConstExpression,
    expected: &[OperandType],
) -> result::Result<(), ConstExpressionValidationError> {
    let mut stack = vec![];
    for (i, inst) in expr.0.iter().enumerate() {
        match inst {
            Instruction::I32Const(_) => stack.push(OperandType::I32),
            Instruction::I64Const(_) => stack.push(OperandType::I64),
            Instruction::F32Const(_) => stack.push(OperandType::F32),
            Instruction::F64Const(_) => stack.push(OperandType::F64),
            Instruction::RefNull(rt) => stack.push(OperandType::Ref(*rt)),
            Instruction::RefFunc(idx) => {
                if idx.as_usize() >= ctx.funcs.len() {
                    return Err(ConstExpressionValidationError::Instruction {
                        index: i,
                        name: inst.name(),
                        source: IndexValidationError::function(*idx, ctx.funcs.len()).into(),
                    });
                }
                stack.push(OperandType::Ref(RefType::Func));
            }
            Instruction::GlobalGet(idx) => {
                let gt = ctx.imported_global_at(*idx).map_err(|e| {
                    ConstExpressionValidationError::Instruction {
                        index: i,
                        name: inst.name(),
                        source: e.into(),
                    }
                })?;

                if matches!(gt.mutflag, MutabilityFlag::Const) {
                    stack.push(OperandType::from(gt.type_));
                } else {
                    return Err(ConstExpressionValidationError::GlobalNotAllowed {
                        inst_index: i,
                        global_index: idx.0 as usize,
                    });
                }
            }
            Instruction::End => break,
            _ => {
                return Err(ConstExpressionValidationError::InstructionNotAllowed {
                    index: i,
                    name: inst.name(),
                });
            }
        }
    }
    if stack == expected {
        Ok(())
    } else {
        Err(ConstExpressionValidationError::ResultTypeMismatch {
            expected: expected.to_vec(),
            actual: stack,
        })
    }
}

fn fmt_value_type_vec(f: &mut fmt::Formatter<'_>, items: &[OperandType]) -> fmt::Result {
    write!(f, "[")?;
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            write!(f, ", ")?;
        }
        write!(f, "{item}")?;
    }
    write!(f, "]")
}

/// Const Expression Validation Error
#[derive(Debug)]
#[non_exhaustive]
pub enum ConstExpressionValidationError {
    GlobalNotAllowed {
        inst_index: usize,
        global_index: usize,
    },
    InstructionNotAllowed {
        index: usize,
        name: &'static str,
    },
    Instruction {
        index: usize,
        name: &'static str,
        source: InstructionValidationError,
    },
    ResultTypeMismatch {
        expected: Vec<OperandType>,
        actual: Vec<OperandType>,
    },
}

impl error::Error for ConstExpressionValidationError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Self::Instruction {
                index: _,
                name: _,
                source,
            } => Some(source),
            _ => None,
        }
    }
}

impl fmt::Display for ConstExpressionValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Instruction { index, name, .. } => {
                write!(f, "validating instruction at index {index} ({name})")
            }
            Self::ResultTypeMismatch { expected, actual } => {
                write!(f, "type mismatch, expected:")?;
                fmt_value_type_vec(f, expected)?;
                write!(f, ", got:")?;
                fmt_value_type_vec(f, actual)
            }
            Self::GlobalNotAllowed {
                inst_index,
                global_index,
            } => {
                write!(
                    f,
                    "global.get({global_index}) at index {inst_index} is not allowed, constant expression required"
                )
            }
            Self::InstructionNotAllowed { index, name } => write!(
                f,
                "instruction at index {index} ({name}) is not allowed in a constant expression"
            ),
        }
    }
}
