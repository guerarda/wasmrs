use std::result;

use crate::instructions::Instruction;
use crate::validation::instructions::InstructionValidationError;
use crate::validation::{CtrlFrame, Validator, ValueType};

impl Validator {
    pub fn push_val(&mut self, val: ValueType) {
        self.vals.push(val);
    }

    pub fn push_vals(&mut self, vals: &[ValueType]) {
        self.vals.extend_from_slice(vals);
    }

    pub fn pop_vals_expect(
        &mut self,
        expected: &[ValueType],
    ) -> result::Result<Vec<ValueType>, InstructionValidationError> {
        let mut res = vec![];
        for t in expected.iter().rev() {
            res.push(self.pop_val_expect(*t)?);
        }

        Ok(res)
    }

    pub fn pop_val(&mut self) -> result::Result<ValueType, InstructionValidationError> {
        let last = self.ctrls.last().expect("unexpected empty control stack");
        if self.vals.len() == last.height && last.unreachable {
            return Ok(ValueType::Unknown);
        }

        if self.vals.len() == last.height {
            return Err(InstructionValidationError::value_stack_underflow());
        }

        Ok(self.vals.pop().expect("unexpected empty value stack"))
    }

    pub fn pop_val_expect(
        &mut self,
        expected: ValueType,
    ) -> result::Result<ValueType, InstructionValidationError> {
        let actual = self.pop_val()?;
        if actual != expected && actual != ValueType::Unknown && expected != ValueType::Unknown {
            return Err(InstructionValidationError::type_mismatch());
        }
        Ok(actual)
    }

    pub fn pop_ref(&mut self) -> result::Result<ValueType, InstructionValidationError> {
        let actual = self.pop_val()?;
        if actual != ValueType::Unknown && !actual.is_ref() {
            return Err(InstructionValidationError::type_mismatch());
        }
        Ok(actual)
    }

    pub fn push_ctrl(&mut self, opcode: Instruction, start: Vec<ValueType>, end: Vec<ValueType>) {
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
        self.vals.resize(last.height, ValueType::Unknown);
        last.unreachable = true;
    }
}
