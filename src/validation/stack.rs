use std::result;

use crate::ValType;
use crate::instructions::Instruction;
use crate::validation::instructions::InstructionValidationError;
use crate::validation::{CtrlFrame, OperandType, Validator};

impl Validator {
    pub fn push_val(&mut self, val: impl Into<OperandType>) {
        self.vals.push(val.into());
    }

    pub fn push_vals(&mut self, vals: &[ValType]) {
        for &v in vals {
            self.push_val(v);
        }
    }

    pub fn pop_vals_expect(
        &mut self,
        expected: &[ValType],
    ) -> result::Result<Vec<OperandType>, InstructionValidationError> {
        let mut res = vec![];
        for t in expected.iter().rev() {
            res.push(self.pop_val_expect(*t)?);
        }

        Ok(res)
    }

    pub fn pop_val(&mut self) -> result::Result<OperandType, InstructionValidationError> {
        let last = self.ctrls.last().expect("unexpected empty control stack");
        if self.vals.len() == last.height && last.unreachable {
            return Ok(OperandType::Unknown);
        }

        if self.vals.len() == last.height {
            return Err(InstructionValidationError::value_stack_underflow());
        }

        Ok(self.vals.pop().expect("unexpected empty value stack"))
    }

    pub fn pop_val_expect(
        &mut self,
        expected: impl Into<OperandType>,
    ) -> result::Result<OperandType, InstructionValidationError> {
        let actual = self.pop_val()?;
        let expected = expected.into();

        if actual != expected && actual != OperandType::Unknown && expected != OperandType::Unknown
        {
            return Err(InstructionValidationError::type_mismatch());
        }
        Ok(actual)
    }

    pub fn pop_ref(&mut self) -> result::Result<OperandType, InstructionValidationError> {
        let actual = self.pop_val()?;
        if actual != OperandType::Unknown && !actual.is_ref() {
            return Err(InstructionValidationError::type_mismatch());
        }
        Ok(actual)
    }

    pub fn push_ctrl(&mut self, opcode: Instruction, start: Vec<ValType>, end: Vec<ValType>) {
        let height = self.vals.len();
        self.push_vals(&start);
        self.ctrls.push(CtrlFrame {
            opcode,
            start_types: start,
            end_types: end,
            height,
            unreachable: false,
        });
    }

    pub fn pop_ctrl(&mut self) -> result::Result<CtrlFrame, InstructionValidationError> {
        let frame = self
            .ctrls
            .last()
            .ok_or_else(InstructionValidationError::control_stack_underflow)?;
        let height = frame.height;

        // need to clone here because pop_vals_expect below
        // needs a mutable ref
        let end_types = frame.end_types.clone();

        let _ = self.pop_vals_expect(&end_types)?;
        if self.vals.len() != height {
            return Err(InstructionValidationError::type_mismatch());
        }
        Ok(self.ctrls.pop().expect("unexpected empty control stack"))
    }

    /// Marks the current frame as unreachable
    pub fn unreachable(&mut self) {
        let last = self
            .ctrls
            .last_mut()
            .expect("unexpected empty control stack");
        self.vals.resize(last.height, OperandType::Unknown);
        last.unreachable = true;
    }
}
