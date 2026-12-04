use std::collections::HashSet;
use std::{error, fmt, result};

use crate::binary::module::Module;
use crate::binary::sections::code::{CodeEntry, FuncLocal};
use crate::binary::sections::element::ElementSegmentItems;
use crate::binary::sections::global::MutabilityFlag;
use crate::binary::types::{
    BlockType, FuncIndex, FuncType, LabelIndex, MemArg, MemIndex, RefType, ValType,
};
use crate::instructions::Instruction;
use crate::validation::{CtrlFrame, IndexValidationError, Validator, ValueType};

/// Converts a Block Type into a ([t1*], [t2*])
fn block_type(
    bt: &BlockType,
    module: &Module,
) -> result::Result<(Vec<ValueType>, Vec<ValueType>), InstructionValidationError> {
    Ok(match bt {
        BlockType::Empty => (vec![], vec![]),
        BlockType::Value(vt) => (vec![], vec![vt.into()]),
        BlockType::Index(idx) => {
            let t = &module
                .types
                .as_ref()
                .and_then(|t| t.get(idx.as_usize()))
                .ok_or_else(|| IndexValidationError::ty(*idx, module.type_count()))?;

            (
                t.params.iter().copied().map(|v| (&v).into()).collect(),
                t.results.iter().copied().map(|v| (&v).into()).collect(),
            )
        }
    })
}

/// Return the type of the function local at the given index
fn local_type(
    functype: &FuncType,
    locals: &[FuncLocal],
    idx: u32,
) -> result::Result<ValueType, IndexValidationError> {
    if let Some(param) = functype.params.get(idx as usize) {
        return Ok(param.into());
    }
    let local_idx = idx - functype.params.len() as u32;
    let mut count: u32 = 0;

    for local in locals {
        if local_idx < count + local.count {
            return Ok(local.valtype.into());
        }
        count += local.count;
    }
    Err(IndexValidationError::local(
        idx,
        count as usize + functype.params.len(),
    ))
}

/// Returns the label_types for the nth frame from the top
fn label_types(n: LabelIndex, frames: &[CtrlFrame]) -> &[ValueType] {
    let frame = &frames[frames.len() - n.as_usize() - 1];
    if matches!(frame.opcode, Instruction::Loop(_)) {
        &frame.start_types
    } else {
        &frame.end_types
    }
}

impl Validator {
    /// Validate that the memory alignment does not exceed the natural
    /// alignment for the given byte size
    fn validate_mem_alignment(
        memarg: &MemArg,
        byte_size: u32,
    ) -> result::Result<(), InstructionValidationError> {
        if (1 << memarg.align) > byte_size {
            Err(InstructionValidationError::invalid_mem_alignment())
        } else {
            Ok(())
        }
    }

    fn validate_binop(
        &mut self,
        valtype: ValType,
    ) -> result::Result<(), InstructionValidationError> {
        // [t t] -> [t]
        let valtype = valtype.into();
        self.pop_val_expect(valtype)?;
        self.pop_val_expect(valtype)?;
        self.push_val(valtype);
        Ok(())
    }

    fn validate_unop(
        &mut self,
        valtype: ValType,
    ) -> result::Result<(), InstructionValidationError> {
        // [t] -> [t]
        let valtype = valtype.into();
        self.pop_val_expect(valtype)?;
        self.push_val(valtype);
        Ok(())
    }

    fn validate_convop(
        &mut self,
        from_valtype: ValType,
        to_valtype: ValType,
    ) -> result::Result<(), InstructionValidationError> {
        // [t1] -> [t2]
        let from_valtype = from_valtype.into();
        let to_valtype = to_valtype.into();
        self.pop_val_expect(from_valtype)?;
        self.push_val(to_valtype);
        Ok(())
    }

    fn validate_compop(
        &mut self,
        valtype: ValType,
    ) -> result::Result<(), InstructionValidationError> {
        // [t t] -> [i32]
        let valtype = valtype.into();
        self.pop_val_expect(valtype)?;
        self.pop_val_expect(valtype)?;
        self.push_val(ValueType::I32);
        Ok(())
    }

    fn validate_mem_load(
        &mut self,
        module: &Module,
        memarg: &MemArg,
        byte_size: u32,
        valuetype: ValType,
    ) -> result::Result<(), InstructionValidationError> {
        // mems[0] is defined in the context
        let _ = Self::mem_type_at(module, MemIndex::ZERO)?;

        // alignment not larger than bit width
        Self::validate_mem_alignment(memarg, byte_size)?;

        // [i32] -> [t]
        self.pop_val_expect(ValueType::I32)?;
        self.push_val(valuetype.into());
        Ok(())
    }

    fn validate_mem_store(
        &mut self,
        module: &Module,
        memarg: &MemArg,
        byte_size: u32,
        valuetype: ValType,
    ) -> result::Result<(), InstructionValidationError> {
        // mems[0] is defined in the context
        let _ = Self::mem_type_at(module, MemIndex::ZERO)?;

        // alignment not larger than bit width
        Self::validate_mem_alignment(memarg, byte_size)?;

        // [i32 t] -> []
        self.pop_val_expect(valuetype.into())?;
        self.pop_val_expect(ValueType::I32)?;
        Ok(())
    }

    pub(crate) fn validate_instruction(
        &mut self,
        instruction: &Instruction,
        functype: &FuncType,
        entry: &CodeEntry,
        module: &Module,
        declared_refs: &HashSet<FuncIndex>,
    ) -> result::Result<(), InstructionValidationError> {
        match instruction {
            Instruction::Unreachable => self.unreachable(),
            Instruction::Nop => (),
            Instruction::Block(bt) => {
                let (t1, t2) = block_type(bt, module)?;
                self.pop_vals_expect(&t1)?;
                self.push_ctrl(Instruction::Block(*bt), t1, t2);
            }
            Instruction::Loop(bt) => {
                let (t1, t2) = block_type(bt, module)?;
                self.pop_vals_expect(&t1)?;
                self.push_ctrl(Instruction::Loop(*bt), t1, t2);
            }
            Instruction::If(bt) => {
                // [t1* i32] -> [t2*]
                let (t1, t2) = block_type(bt, module)?;

                self.pop_val_expect(ValueType::I32)?;
                self.pop_vals_expect(&t1)?;

                self.push_ctrl(Instruction::If(*bt), t1, t2);
            }
            Instruction::Else => {
                let frame = self.pop_ctrl()?;
                if !matches!(frame.opcode, Instruction::If(_)) {
                    return Err(InstructionValidationError::else_without_matching_if());
                }
                self.push_ctrl(Instruction::Else, frame.start_types, frame.end_types)
            }
            Instruction::End => {
                let frame = self.pop_ctrl()?;
                if matches!(frame.opcode, Instruction::If(_))
                    && frame.start_types != frame.end_types
                {
                    return Err(InstructionValidationError::type_mismatch());
                }
                self.push_vals(&frame.end_types);
            }
            Instruction::Br(n) => {
                if self.ctrls.len() <= n.as_usize() {
                    return Err(InstructionValidationError::control_stack_underflow());
                }
                // FIXME Avoid Copy. pop_vals must be in ValueStack impl
                let lt = label_types(*n, &self.ctrls).to_vec();
                self.pop_vals_expect(&lt)?;
                self.unreachable();
            }
            Instruction::BrIf(n) => {
                if self.ctrls.len() <= n.as_usize() {
                    return Err(InstructionValidationError::control_stack_underflow());
                }
                self.pop_val_expect(ValueType::I32)?;

                // FIXME Avoid Copy. pop_vals must be in ValueStack impl
                let lt = label_types(*n, &self.ctrls).to_vec();
                self.pop_vals_expect(&lt)?;
                self.push_vals(&lt);
            }
            Instruction::BrTable(idx) => {
                self.pop_val_expect(ValueType::I32)?;

                // Verify the default target exists and get its arity
                if self.ctrls.len() <= idx.default.as_usize() {
                    return Err(InstructionValidationError::control_stack_underflow());
                }
                let m_types = label_types(idx.default, &self.ctrls).to_vec();
                let arity = m_types.len();

                for n in &idx.labels {
                    // For each possible target, verify the arity matches
                    // the default target's. And that its types are
                    // compatible with what's currently on the stack.
                    if self.ctrls.len() <= n.as_usize() {
                        return Err(InstructionValidationError::control_stack_underflow());
                    }
                    let n_types = label_types(*n, &self.ctrls).to_vec();
                    if n_types.len() != arity {
                        return Err(InstructionValidationError::type_mismatch());
                    }
                    let mut actual = self.pop_vals_expect(&n_types)?;
                    actual.reverse();
                    self.push_vals(&actual);
                }

                self.pop_vals_expect(&m_types)?;
                self.unreachable();
            }
            Instruction::Return => {
                let results = self
                    .ctrls
                    .first()
                    .expect("unexpected empty control stack")
                    .end_types
                    .clone();

                self.pop_vals_expect(&results)?;
                self.unreachable();
            }
            Instruction::Call(idx) => {
                // [t1*] -> [t2*]
                let func_type = Self::func_type_at(module, *idx)?;
                let params: Vec<ValueType> =
                    func_type.params.iter().copied().map(|v| v.into()).collect();
                self.pop_vals_expect(&params)?;

                let results: Vec<ValueType> = func_type
                    .results
                    .iter()
                    .copied()
                    .map(|v| v.into())
                    .collect();

                self.push_vals(&results);
            }
            Instruction::CallIndirect((type_idx, table_idx)) => {
                // [t1* i32] -> [t2*]
                let table_type = Self::table_type_at(module, *table_idx)?;
                if !matches!(table_type.elemtype, RefType::Func) {
                    return Err(InstructionValidationError::table_type_mismatch());
                }

                self.pop_val_expect(ValueType::I32)?;

                let func_type = Self::type_at(module, *type_idx)?;
                let params: Vec<ValueType> =
                    func_type.params.iter().copied().map(|v| v.into()).collect();
                self.pop_vals_expect(&params)?;

                let results: Vec<ValueType> = func_type
                    .results
                    .iter()
                    .copied()
                    .map(|v| v.into())
                    .collect();

                self.push_vals(&results);
            }

            Instruction::Drop => {
                // [t] -> []
                self.pop_val()?;
            }
            Instruction::Select => {
                // [t t i32] -> [t]
                self.pop_val_expect(ValueType::I32)?;
                let t1 = self.pop_val()?;
                let t2 = self.pop_val()?;

                let is_num_or_vec =
                    |t: &ValueType| t.is_num() || t.is_vec() || *t == ValueType::Unknown;

                if !is_num_or_vec(&t1) || !is_num_or_vec(&t2) {
                    return Err(InstructionValidationError::type_mismatch());
                }

                if t1 != t2 && t1 != ValueType::Unknown && t2 != ValueType::Unknown {
                    return Err(InstructionValidationError::type_mismatch());
                }

                self.push_val(if t1 == ValueType::Unknown { t2 } else { t1 });
            }
            Instruction::SelectT(vt) => {
                // [t t i32] -> [t]
                let [t] = vt.as_slice() else {
                    return Err(InstructionValidationError::invalid_select_types());
                };

                let t = t.into();
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(t)?;
                self.pop_val_expect(t)?;
                self.push_val(t);
            }
            Instruction::LocalGet(idx) => {
                // [] -> [t]
                let vt = local_type(functype, &entry.locals, *idx)?;
                self.push_val(vt);
            }
            Instruction::LocalSet(idx) => {
                // [t] -> []
                let vt = local_type(functype, &entry.locals, *idx)?;
                self.pop_val_expect(vt)?;
            }
            Instruction::LocalTee(idx) => {
                // [t] -> [t]
                let vt = local_type(functype, &entry.locals, *idx)?;
                self.pop_val_expect(vt)?;
                self.push_val(vt);
            }
            Instruction::GlobalGet(idx) => {
                // [] -> [t]
                let gt = Self::global_type_at(module, *idx)?;
                self.push_val(gt.into());
            }
            Instruction::GlobalSet(idx) => {
                // [t] -> []
                let gt = Self::global_type_at(module, *idx)?;
                if matches!(gt.mutflag, MutabilityFlag::Const) {
                    return Err(InstructionValidationError::immutable_global());
                }
                self.pop_val_expect(gt.into())?;
            }
            Instruction::TableGet(idx) => {
                // [at] -> [t]
                self.pop_val_expect(ValueType::I32)?;
                let t = Self::table_type_at(module, *idx)?;
                self.push_val(t.elemtype.into());
            }
            Instruction::TableSet(idx) => {
                // [at t] -> []
                let t = Self::table_type_at(module, *idx)?;
                self.pop_val_expect(t.elemtype.into())?;
                self.pop_val_expect(ValueType::I32)?;
            }
            Instruction::I32Load(memarg) => {
                self.validate_mem_load(module, memarg, 4, ValType::I32)?;
            }
            Instruction::I64Load(memarg) => {
                self.validate_mem_load(module, memarg, 8, ValType::I64)?;
            }
            Instruction::F32Load(memarg) => {
                self.validate_mem_load(module, memarg, 4, ValType::F32)?;
            }
            Instruction::F64Load(memarg) => {
                self.validate_mem_load(module, memarg, 8, ValType::F64)?;
            }
            Instruction::I32Load8S(memarg) | Instruction::I32Load8U(memarg) => {
                self.validate_mem_load(module, memarg, 1, ValType::I32)?;
            }
            Instruction::I32Load16S(memarg) | Instruction::I32Load16U(memarg) => {
                self.validate_mem_load(module, memarg, 2, ValType::I32)?;
            }
            Instruction::I64Load8S(memarg) | Instruction::I64Load8U(memarg) => {
                self.validate_mem_load(module, memarg, 1, ValType::I64)?;
            }
            Instruction::I64Load16S(memarg) | Instruction::I64Load16U(memarg) => {
                self.validate_mem_load(module, memarg, 2, ValType::I64)?;
            }
            Instruction::I64Load32S(memarg) | Instruction::I64Load32U(memarg) => {
                self.validate_mem_load(module, memarg, 4, ValType::I64)?;
            }
            Instruction::I32Store(memarg) => {
                self.validate_mem_store(module, memarg, 4, ValType::I32)?;
            }
            Instruction::I64Store(memarg) => {
                self.validate_mem_store(module, memarg, 8, ValType::I64)?;
            }
            Instruction::F32Store(memarg) => {
                self.validate_mem_store(module, memarg, 4, ValType::F32)?;
            }
            Instruction::F64Store(memarg) => {
                self.validate_mem_store(module, memarg, 8, ValType::F64)?;
            }
            Instruction::I32Store8(memarg) => {
                self.validate_mem_store(module, memarg, 1, ValType::I32)?;
            }
            Instruction::I32Store16(memarg) => {
                self.validate_mem_store(module, memarg, 2, ValType::I32)?;
            }
            Instruction::I64Store8(memarg) => {
                self.validate_mem_store(module, memarg, 1, ValType::I64)?;
            }
            Instruction::I64Store16(memarg) => {
                self.validate_mem_store(module, memarg, 2, ValType::I64)?;
            }
            Instruction::I64Store32(memarg) => {
                self.validate_mem_store(module, memarg, 4, ValType::I64)?;
            }
            Instruction::MemorySize(idx) => {
                // mems[0] is defined in the context
                let _ = Self::mem_type_at(module, *idx)?;

                // [] -> [i32]
                self.push_val(ValueType::I32);
            }
            Instruction::MemoryGrow(idx) => {
                // mems[0] is defined in the context
                let _ = Self::mem_type_at(module, *idx)?;

                // [i32] -> [i32]
                self.pop_val_expect(ValueType::I32)?;
                self.push_val(ValueType::I32);
            }
            Instruction::I32Const(_) => self.push_val(ValueType::I32),
            Instruction::I64Const(_) => self.push_val(ValueType::I64),
            Instruction::F32Const(_) => self.push_val(ValueType::F32),
            Instruction::F64Const(_) => self.push_val(ValueType::F64),
            Instruction::I32Eqz => {
                // [i32] -> [i32]
                self.pop_val_expect(ValueType::I32)?;
                self.push_val(ValueType::I32);
            }

            Instruction::I32Eq
            | Instruction::I32Ne
            | Instruction::I32LtS
            | Instruction::I32LtU
            | Instruction::I32LeS
            | Instruction::I32LeU
            | Instruction::I32GtS
            | Instruction::I32GtU
            | Instruction::I32GeS
            | Instruction::I32GeU => self.validate_compop(ValType::I32)?,

            Instruction::I64Eqz => {
                // [i64] -> [i32]
                self.pop_val_expect(ValueType::I64)?;
                self.push_val(ValueType::I32);
            }

            Instruction::I64Eq
            | Instruction::I64Ne
            | Instruction::I64LtS
            | Instruction::I64LtU
            | Instruction::I64GtS
            | Instruction::I64GtU
            | Instruction::I64LeS
            | Instruction::I64LeU
            | Instruction::I64GeS
            | Instruction::I64GeU => self.validate_compop(ValType::I64)?,

            Instruction::F32Eq
            | Instruction::F32Ne
            | Instruction::F32Lt
            | Instruction::F32Gt
            | Instruction::F32Le
            | Instruction::F32Ge => self.validate_compop(ValType::F32)?,

            Instruction::F64Eq
            | Instruction::F64Ne
            | Instruction::F64Lt
            | Instruction::F64Gt
            | Instruction::F64Le
            | Instruction::F64Ge => self.validate_compop(ValType::F64)?,

            Instruction::I32Clz | Instruction::I32Ctz | Instruction::I32Popcnt => {
                self.validate_unop(ValType::I32)?
            }
            Instruction::I32Add
            | Instruction::I32Sub
            | Instruction::I32Mul
            | Instruction::I32DivS
            | Instruction::I32DivU
            | Instruction::I32RemS
            | Instruction::I32RemU
            | Instruction::I32And
            | Instruction::I32Or
            | Instruction::I32Xor
            | Instruction::I32Shl
            | Instruction::I32ShrS
            | Instruction::I32ShrU
            | Instruction::I32Rotl
            | Instruction::I32Rotr => self.validate_binop(ValType::I32)?,

            Instruction::I64Clz | Instruction::I64Ctz | Instruction::I64Popcnt => {
                self.validate_unop(ValType::I64)?
            }

            Instruction::I64Add
            | Instruction::I64Sub
            | Instruction::I64Mul
            | Instruction::I64DivS
            | Instruction::I64DivU
            | Instruction::I64RemS
            | Instruction::I64RemU
            | Instruction::I64And
            | Instruction::I64Or
            | Instruction::I64Xor
            | Instruction::I64Shl
            | Instruction::I64ShrS
            | Instruction::I64ShrU
            | Instruction::I64Rotl
            | Instruction::I64Rotr => self.validate_binop(ValType::I64)?,

            Instruction::F32Abs
            | Instruction::F32Neg
            | Instruction::F32Ceil
            | Instruction::F32Floor
            | Instruction::F32Trunc
            | Instruction::F32Nearest
            | Instruction::F32Sqrt => self.validate_unop(ValType::F32)?,

            Instruction::F32Add
            | Instruction::F32Sub
            | Instruction::F32Mul
            | Instruction::F32Div
            | Instruction::F32Min
            | Instruction::F32Max
            | Instruction::F32Copysign => self.validate_binop(ValType::F32)?,

            Instruction::F64Abs
            | Instruction::F64Neg
            | Instruction::F64Ceil
            | Instruction::F64Floor
            | Instruction::F64Trunc
            | Instruction::F64Nearest
            | Instruction::F64Sqrt => self.validate_unop(ValType::F64)?,

            Instruction::F64Add
            | Instruction::F64Sub
            | Instruction::F64Mul
            | Instruction::F64Div
            | Instruction::F64Min
            | Instruction::F64Max
            | Instruction::F64Copysign => self.validate_binop(ValType::F64)?,

            Instruction::I32WrapI64 => self.validate_convop(ValType::I64, ValType::I32)?,
            Instruction::I32TruncF32S | Instruction::I32TruncF32U => {
                self.validate_convop(ValType::F32, ValType::I32)?;
            }
            Instruction::I32TruncF64S | Instruction::I32TruncF64U => {
                self.validate_convop(ValType::F64, ValType::I32)?
            }
            Instruction::I64ExtendI32S | Instruction::I64ExtendI32U => {
                self.validate_convop(ValType::I32, ValType::I64)?
            }
            Instruction::I64TruncF32S | Instruction::I64TruncF32U => {
                self.validate_convop(ValType::F32, ValType::I64)?
            }
            Instruction::I64TruncF64S | Instruction::I64TruncF64U => {
                self.validate_convop(ValType::F64, ValType::I64)?
            }
            Instruction::F32ConvertI32S | Instruction::F32ConvertI32U => {
                self.validate_convop(ValType::I32, ValType::F32)?;
            }
            Instruction::F32ConvertI64S | Instruction::F32ConvertI64U => {
                self.validate_convop(ValType::I64, ValType::F32)?;
            }
            Instruction::F32DemoteF64 => {
                self.validate_convop(ValType::F64, ValType::F32)?;
            }

            Instruction::F64ConvertI32S | Instruction::F64ConvertI32U => {
                self.validate_convop(ValType::I32, ValType::F64)?;
            }
            Instruction::F64ConvertI64S | Instruction::F64ConvertI64U => {
                self.validate_convop(ValType::I64, ValType::F64)?
            }
            Instruction::F64PromoteF32 => self.validate_convop(ValType::F32, ValType::F64)?,

            Instruction::I32ReinterpretF32 => self.validate_convop(ValType::F32, ValType::I32)?,
            Instruction::I64ReinterpretF64 => self.validate_convop(ValType::F64, ValType::I64)?,
            Instruction::F32ReinterpretI32 => self.validate_convop(ValType::I32, ValType::F32)?,
            Instruction::F64ReinterpretI64 => self.validate_convop(ValType::I64, ValType::F64)?,
            Instruction::I32Extend8S | Instruction::I32Extend16S => {
                self.validate_convop(ValType::I32, ValType::I32)?
            }
            Instruction::I64Extend8S | Instruction::I64Extend16S | Instruction::I64Extend32S => {
                self.validate_convop(ValType::I64, ValType::I64)?
            }

            Instruction::RefNull(rt) => self.push_val(ValueType::Ref(*rt)),
            Instruction::RefIsNull => {
                self.pop_ref()?;
                self.push_val(ValueType::I32);
            }
            Instruction::RefFunc(idx) => {
                // Check that the function index is valid in this module
                if idx.as_usize() >= module.func_count() {
                    return Err(IndexValidationError::function(*idx, module.func_count()).into());
                }
                // Check that the function index has been declared for use
                // as reference.
                if !declared_refs.contains(idx) {
                    return Err(InstructionValidationError::undeclared_function_reference());
                }

                self.push_val(ValueType::Ref(RefType::Func))
            }

            Instruction::I32TruncSatF32S | Instruction::I32TruncSatF32U => {
                self.validate_convop(ValType::F32, ValType::I32)?
            }
            Instruction::I32TruncSatF64S | Instruction::I32TruncSatF64U => {
                self.validate_convop(ValType::F64, ValType::I32)?
            }
            Instruction::I64TruncSatF32S | Instruction::I64TruncSatF32U => {
                self.validate_convop(ValType::F32, ValType::I64)?
            }
            Instruction::I64TruncSatF64S | Instruction::I64TruncSatF64U => {
                self.validate_convop(ValType::F64, ValType::I64)?
            }
            Instruction::MemoryInit((dataidx, memidx)) => {
                // [at, i32, i32] -> []
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;

                // memory exists
                Self::mem_type_at(module, *memidx)?;

                // data exists
                if module
                    .data
                    .as_ref()
                    .is_none_or(|data| dataidx.as_usize() >= data.len())
                {
                    return Err(IndexValidationError::data(*dataidx, module.data_count()).into());
                }
            }
            Instruction::DataDrop(idx) => {
                if module
                    .data
                    .as_ref()
                    .is_none_or(|data| idx.as_usize() >= data.len())
                {
                    return Err(IndexValidationError::data(*idx, module.data_count()).into());
                }
            }
            Instruction::MemoryCopy((dstidx, srcidx)) => {
                // [at at at] -> []
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;

                // mems exist
                Self::mem_type_at(module, *dstidx)?;
                Self::mem_type_at(module, *srcidx)?;
            }
            Instruction::MemoryFill(memidx) => {
                // [at i32 at] -> []
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;

                // mem exist
                Self::mem_type_at(module, *memidx)?;
            }
            Instruction::TableInit((elemidx, tableidx)) => {
                // [at, i32, i32] -> []
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;

                // table exists
                let tabletype = Self::table_type_at(module, *tableidx)?;

                // element exists
                let elems = module.elements.as_deref().unwrap_or(&[]);
                let elem = elems
                    .get(elemidx.as_usize())
                    .ok_or_else(|| IndexValidationError::element(*elemidx, elems.len()))?;

                let elemtype = match elem.items {
                    ElementSegmentItems::Functions(_) => RefType::Func,
                    ElementSegmentItems::Expressions(rt, ..) => rt,
                };

                if elemtype != tabletype.elemtype {
                    return Err(InstructionValidationError::type_mismatch());
                }
            }
            Instruction::ElemDrop(idx) => {
                let count = module.elements.as_ref().map_or(0, Vec::len);
                if idx.as_usize() >= count {
                    return Err(IndexValidationError::element(*idx, count).into());
                }
            }
            Instruction::TableCopy((dstidx, srcidx)) => {
                // [at at at] -> []
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(ValueType::I32)?;

                let dst_type = Self::table_type_at(module, *dstidx)?;
                let src_type = Self::table_type_at(module, *srcidx)?;

                if src_type.elemtype != dst_type.elemtype {
                    return Err(InstructionValidationError::type_mismatch());
                }
            }
            Instruction::TableGrow(idx) => {
                // [t at] -> [at]
                let tabletype = Self::table_type_at(module, *idx)?;
                self.pop_val_expect(ValueType::I32)?;
                self.pop_val_expect(tabletype.elemtype.into())?;

                self.push_val(ValueType::I32);
            }
            Instruction::TableSize(idx) => {
                // [] -> [at]
                Self::table_type_at(module, *idx)?;
                self.push_val(ValueType::I32);
            }
            Instruction::TableFill(idx) => {
                // [at t at] -> []
                self.pop_val_expect(ValueType::I32)?;

                let tabletype = Self::table_type_at(module, *idx)?;
                self.pop_val_expect(tabletype.elemtype.into())?;

                self.pop_val_expect(ValueType::I32)?;
                Self::table_type_at(module, *idx)?;
            }
        }
        Ok(())
    }
}

/// Instruction Validation Error
#[derive(Debug)]
#[non_exhaustive]
pub enum InstructionValidationError {
    ControlStackUnderflow,
    ValueStackUnderflow,
    TypeMismatch,
    TableTypeMismatch,
    ElseWithoutMatchingIf,
    UndeclaredFunctionReference,
    ImmutableGlobal,
    InvalidSelectTypes,
    InvalidMemAlignment,
    InvalidIndex(IndexValidationError),
}

macro_rules! error_constructors {
    ($($name:ident => $variant:ident), *$(,)?) =>  {
        $(
            pub fn $name() -> Self {
                Self::with_debug_break(Self::$variant)
            }
        )*
    }
}

impl InstructionValidationError {
    fn with_debug_break(e: InstructionValidationError) -> InstructionValidationError {
        #[cfg(feature = "debug-errors")]
        dbg_breakpoint::breakpoint_if_debugging();
        e
    }

    error_constructors! {
        control_stack_underflow => ControlStackUnderflow,
        value_stack_underflow => ValueStackUnderflow,
        type_mismatch => TypeMismatch,
        table_type_mismatch => TableTypeMismatch,
        else_without_matching_if => ElseWithoutMatchingIf,
        undeclared_function_reference => UndeclaredFunctionReference,
        immutable_global => ImmutableGlobal,
        invalid_select_types => InvalidSelectTypes,
        invalid_mem_alignment => InvalidMemAlignment,
    }
}

impl From<IndexValidationError> for InstructionValidationError {
    fn from(value: IndexValidationError) -> Self {
        InstructionValidationError::InvalidIndex(value)
    }
}

impl error::Error for InstructionValidationError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match &self {
            Self::InvalidIndex(e) => Some(e),
            _ => None,
        }
    }
}

impl fmt::Display for InstructionValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self {
            Self::ControlStackUnderflow => write!(f, "control stack underflow"),
            Self::ValueStackUnderflow => write!(f, "value stack underflow"),
            Self::TypeMismatch => write!(f, "type mismatch"),
            Self::TableTypeMismatch => write!(f, "table type mismatch"),
            Self::ElseWithoutMatchingIf => write!(f, "else without matching if"),
            Self::UndeclaredFunctionReference => write!(f, "undeclared function reference"),
            Self::ImmutableGlobal => write!(f, "immutable global"),
            Self::InvalidSelectTypes => write!(f, "select types must have exactly one entry"),
            Self::InvalidMemAlignment => write!(f, "invalid mem alignment"),
            Self::InvalidIndex(_) => write!(f, "invalid index"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary::module::decode_bytes;
    use crate::validation::{
        FunctionValidationError, IndexSpace, ValidationError, validate_module,
    };

    #[test]
    fn test_type_unary_operand_empty() -> anyhow::Result<()> {
        let wat = r#"
            (func (i32.eqz) (drop))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_block_type_index_out_of_range() -> anyhow::Result<()> {
        // 1 type and 0 tables, so a count taken from the wrong
        // section shows up in the error.
        let wat = r#"
            (module
                (type (func))
                (func (type 0)
                    (block (type 1))))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            matches!(
                result,
                Err(ValidationError::Function {
                    index: 0,
                    source: FunctionValidationError::Instruction {
                        index: 0,
                        name: _,
                        kind: InstructionValidationError::InvalidIndex(IndexValidationError {
                            space: IndexSpace::Type,
                            index: 1,
                            count: 1
                        })
                    }
                })
            ),
            "expected invalid type index, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_type_unary_operand_empty_in_block() -> anyhow::Result<()> {
        let wat = r#"
            (func
                (i32.const 0)
                (block
                    (i32.eqz)
                    (drop)))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_type_unary_operand_empty_in_loop() -> anyhow::Result<()> {
        let wat = r#"
            (func
                (i32.const 0)
                (loop
                    (i32.eqz)
                    (drop)))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_type_unary_operand_empty_in_if() -> anyhow::Result<()> {
        let wat = r#"
            (func
                (i32.const 0)
                (i32.const 0)
                (if
                    (then
                        (i32.eqz)
                        (drop))))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_type_unary_operand_empty_in_else() -> anyhow::Result<()> {
        let wat = r#"
            (func
                (i32.const 0)
                (i32.const 0)
                (if (result i32)
                    (then (i32.const 0))
                    (else (i32.eqz)))
                (drop))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_type_unary_operand_empty_in_br() -> anyhow::Result<()> {
        let wat = r#"
            (func
                (i32.const 0)
                (block
                    (br 0 (i32.eqz))
                    (drop)))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_type_unary_operand_empty_in_br_if() -> anyhow::Result<()> {
        let wat = r#"
            (func
                (i32.const 0)
                (block
                    (br_if 0 (i32.eqz) (i32.const 1))
                    (drop)))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_type_unary_operand_empty_in_br_table() -> anyhow::Result<()> {
        let wat = r#"
            (func
                (i32.const 0)
                (block
                    (br_table 0 (i32.eqz))
                    (drop)))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_br_table_operand_type_mismatch() -> anyhow::Result<()> {
        // Both targets expect i32, but the actual branch operand is i64.
        // Pushing target types without checking operands hides this mismatch.
        let wat = r#"
            (module
                (func (result i32)
                    i64.const 42
                    i32.const 0
                    br_table 0 0))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error for i64 branch operand targeting i32, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_type_unary_operand_empty_in_return() -> anyhow::Result<()> {
        let wat = r#"
            (func (return (i32.eqz)) (drop))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_br_if_unbound_label() -> anyhow::Result<()> {
        let wat = r#"
            (module (func $unbound-label (br_if 1 (i32.const 1))))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_type_unary_operand_empty_in_select() -> anyhow::Result<()> {
        let wat = r#"
            (func
                (select (i32.eqz) (i32.const 1) (i32.const 2))
                (drop))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            result.is_err(),
            "expected validation error, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_memory_instructions_unknown_memory() -> anyhow::Result<()> {
        // Each function uses a memory instruction in a module without memory.
        let cases = [
            (
                "memory.size",
                r#"
                    (module
                        (func (result i32)
                            memory.size))
                "#,
                0,
            ),
            (
                "memory.grow",
                r#"
                    (module
                        (func (result i32)
                            i32.const 1
                            memory.grow))
                "#,
                1,
            ),
            (
                "i32.load",
                r#"
                    (module
                        (func (result i32)
                            i32.const 0
                            i32.load))
                "#,
                1,
            ),
            (
                "i32.store",
                r#"
                    (module
                        (func
                            i32.const 0
                            i32.const 0
                            i32.store))
                "#,
                2,
            ),
        ];

        for (name, wat, inst_index) in cases {
            let bytes = wat::parse_str(wat)?;
            let m = decode_bytes(bytes)?;
            let result = validate_module(&m);
            assert!(
                matches!(
                    result,
                    Err(ValidationError::Function {
                        index: 0,
                        source: FunctionValidationError::Instruction {
                            index,
                            name: _,
                            kind: InstructionValidationError::InvalidIndex(IndexValidationError {
                                space: IndexSpace::Memory,
                                index: 0,
                                count: 0
                            })
                        }
                    }) if index == inst_index
                ),
                "{name}: expected invalid memory index, got: {:?}",
                result
            );
        }
        Ok(())
    }

    #[test]
    fn test_table_size_imported_table() -> anyhow::Result<()> {
        let wat = r#"
            (module
                (import "e" "t" (table 1 funcref))
                (func (result i32) table.size))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(result.is_ok(), "expected Ok, got: {:?}", result);
        Ok(())
    }

    #[test]
    fn test_valid_unreached_add() -> anyhow::Result<()> {
        let wat = r#"
            (func (result i32)
                (i32.const 1)
                (unreachable)
                (i32.add)
            )"#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(result.is_ok(), "expected Ok, got: {:?}", result);
        Ok(())
    }

    #[test]
    fn test_valid_unreached_ref_isnull() -> anyhow::Result<()> {
        let wat = r#"
            (func (result i32)
                (i32.const 1)
                (unreachable)
                (ref.is_null)
            )"#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(result.is_ok(), "expected Ok, got: {:?}", result);
        Ok(())
    }

    #[test]
    fn test_invalid_unreached_type_mismatch() -> anyhow::Result<()> {
        let wat = r#"
            (func (result i32)
                (i32.const 1)
                (unreachable)
                (i64.const 2)
                (i32.add)
            )"#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            matches!(result, Err(ValidationError::Function { .. })),
            "expected TypeMismatch, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_local_index_out_of_range() -> anyhow::Result<()> {
        // 3 params + 2 declared locals: the local index space has 5 entries,
        // so index 5 is the first out of range.
        let wat = r#"
            (module
                (func (param i32 i32 i32) (local i64 i64)
                    local.get 5
                    drop))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            matches!(
                result,
                Err(ValidationError::Function {
                    index: 0,
                    source: FunctionValidationError::Instruction {
                        index: 0,
                        name: _,
                        kind: InstructionValidationError::InvalidIndex(IndexValidationError {
                            space: IndexSpace::Local,
                            index: 5,
                            count: 5
                        })
                    }
                })
            ),
            "expected invalid local index, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_data_drop_index_out_of_range() -> anyhow::Result<()> {
        // 1 type and 2 data segments, so a count taken from the wrong
        // section shows up in the error.
        let wat = r#"
            (module
                (func
                    data.drop 2)
                (data "a")
                (data "b"))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            matches!(
                result,
                Err(ValidationError::Function {
                    index: 0,
                    source: FunctionValidationError::Instruction {
                        index: 0,
                        name: _,
                        kind: InstructionValidationError::InvalidIndex(IndexValidationError {
                            space: IndexSpace::Data,
                            index: 2,
                            count: 2
                        })
                    }
                })
            ),
            "expected invalid data index, got: {:?}",
            result
        );
        Ok(())
    }

    #[test]
    fn test_memory_init_data_index_out_of_range() -> anyhow::Result<()> {
        // 1 type and 2 data segments, so a count taken from the wrong
        // section shows up in the error.
        let wat = r#"
            (module
                (memory 1)
                (func
                    i32.const 0
                    i32.const 0
                    i32.const 0
                    memory.init 2)
                (data "a")
                (data "b"))
        "#;
        let bytes = wat::parse_str(wat)?;
        let m = decode_bytes(bytes)?;
        let result = validate_module(&m);
        assert!(
            matches!(
                result,
                Err(ValidationError::Function {
                    index: 0,
                    source: FunctionValidationError::Instruction {
                        index: 3,
                        name: _,
                        kind: InstructionValidationError::InvalidIndex(IndexValidationError {
                            space: IndexSpace::Data,
                            index: 2,
                            count: 2
                        })
                    }
                })
            ),
            "expected invalid data index, got: {:?}",
            result
        );
        Ok(())
    }
}
