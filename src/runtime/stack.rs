use crate::binary::types::LabelIndex;
use crate::runtime::store::FuncAddr;
use crate::runtime::value::Value;

/// A Labels hold the arity of the block, the continuation (`pc`) and
/// the stack height (`sp`) for unwinding on exit.
///
/// We need two arities to handle branching on loops correctly.
/// A loop can be of block type `[t1*] -> [t2*]`. On exiting the loop
/// on an `end` instruction, `end_arity` values needs to be left on the stack
/// Whereas on looping, `br_arity` value sshould remain on the stack.
///
/// For regualar blocks, the `br_arity` and `end_arity` is the same.
#[derive(Debug, Clone)]
pub struct Label {
    pub br_arity: u32,
    pub end_arity: u32,
    pub pc: isize,
    pub sp: usize,
}

impl Label {
    #[must_use]
    pub fn new(br_arity: u32, end_arity: u32, pc: isize, sp: usize) -> Self {
        Self {
            br_arity,
            end_arity,
            pc,
            sp,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub labels: Vec<Label>,
    pub arity: u32,
    pub funcaddr: FuncAddr,
    pub locals: Vec<Value>,
    pub pc: isize,
    pub sp: usize,
}

impl Frame {
    #[must_use]
    pub fn new(arity: u32, funcaddr: FuncAddr, locals: Vec<Value>, sp: usize) -> Self {
        Self {
            labels: vec![],
            arity,
            funcaddr,
            locals,
            pc: -1,
            sp,
        }
    }

    #[must_use]
    pub fn current_label(&self) -> &Label {
        self.labels.last().unwrap()
    }

    pub fn pop_nth_label(&mut self, n: LabelIndex) -> Label {
        let n = n.as_usize();
        let idx = self.labels.len() - n - 1;
        let label = self.labels.swap_remove(idx);
        self.labels.truncate(idx);

        label
    }

    pub fn enter_block(&mut self, arity: u32, pc: isize, sp: usize) {
        self.labels.push(Label::new(arity, arity, pc, sp));
    }
    pub fn enter_loop(&mut self, br_arity: u32, end_arity: u32, pc: isize, sp: usize) {
        self.labels.push(Label::new(br_arity, end_arity, pc, sp));
    }
}
