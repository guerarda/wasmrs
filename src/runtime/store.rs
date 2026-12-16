use std::iter::repeat_n;
use std::{fmt, result};

use crate::binary::sections::code::CodeEntry;
use crate::binary::sections::data::DataSegment;
use crate::binary::sections::global::GlobalType;
use crate::binary::sections::memory::MemType;
use crate::binary::sections::table::TableType;
use crate::binary::types::{FuncType, RefType, TypeIndex, ValType};
use crate::instructions::Instruction;
use crate::limits::{MAX_WASM_32BIT_MEMORY_PAGES, MAX_WASM_TABLE_LEN};
use crate::runtime::instance::ModuleHandle;
use crate::runtime::value::{Ref, Value};
use crate::runtime::{RuntimeError, TrapErrorKind, WASM_MEM_PAGE_BYTE_SIZE};

/// Func Addr
#[derive(Debug, Clone, Copy)]
pub struct FuncAddr(usize);

impl fmt::Display for FuncAddr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Func Body
pub enum FuncBody {
    Wasm(WasmFn),
    Host(HostFn),
}

impl fmt::Debug for FuncBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Wasm(w) => write!(f, "Wasm Function({:?})", w),
            Self::Host(_) => write!(f, "Host Function"),
        }
    }
}

#[derive(Debug)]
pub struct FuncInstance {
    pub ftype: FuncType,
    pub module: ModuleHandle,
    pub body: FuncBody,
}

/// Host Fn
pub type HostFn = Box<dyn Fn(&[Value]) -> result::Result<Vec<Value>, RuntimeError>>;

/// Wasm Function
#[derive(Debug, Clone)]
pub struct WasmFn {
    pub typeidx: TypeIndex,
    pub locals: Vec<ValType>,
    pub expr: Vec<Instruction>,
}

#[derive(Debug)]
pub struct MemoryInstance {
    pub memtype: MemType,
    pub data: Vec<u8>,
}
impl MemoryInstance {
    pub(super) fn init(
        &mut self,
        dst: usize,
        src: usize,
        len: usize,
        data_inst: &DataInstance,
    ) -> result::Result<(), RuntimeError> {
        let dst_end = dst
            .checked_add(len)
            .filter(|&end| end <= self.data.len())
            .ok_or(TrapErrorKind::OutOfBoundsMemoryAccess)?;

        let src_end = src
            .checked_add(len)
            .filter(|&end| end <= data_inst.data.len())
            .ok_or(TrapErrorKind::OutOfBoundsMemoryAccess)?;

        if len == 0 {
            return Ok(());
        }

        self.data[dst..dst_end].copy_from_slice(&data_inst.data[src..src_end]);
        Ok(())
    }

    pub(super) fn size(&self) -> u32 {
        (self.data.len() / WASM_MEM_PAGE_BYTE_SIZE) as u32
    }

    pub(super) fn grow(&mut self, n_pages: u32) -> Option<u32> {
        let sz = self.size();
        let new_sz = match sz.checked_add(n_pages) {
            Some(n) => n,
            _ => return None,
        };

        if new_sz > MAX_WASM_32BIT_MEMORY_PAGES {
            return None;
        }

        if let Some(max_sz) = self.memtype.0.max
            && new_sz > max_sz
        {
            return None;
        }

        let len = new_sz as usize * WASM_MEM_PAGE_BYTE_SIZE;
        self.data.resize(len, 0);

        Some(sz)
    }

    pub(super) fn slice(
        &self,
        base: i32,
        offset: u32,
        len: usize,
    ) -> result::Result<&[u8], RuntimeError> {
        let ea = (base as u32)
            .checked_add(offset)
            .ok_or(TrapErrorKind::OutOfBoundsMemoryAccess)? as usize;

        let end = ea
            .checked_add(len)
            .ok_or(TrapErrorKind::OutOfBoundsMemoryAccess)?;

        if end > self.data.len() {
            return Err(TrapErrorKind::OutOfBoundsMemoryAccess.into());
        }

        Ok(&self.data[ea..end])
    }

    pub(super) fn slice_mut(
        &mut self,
        base: i32,
        offset: u32,
        len: usize,
    ) -> result::Result<&mut [u8], RuntimeError> {
        // Calculate effective address
        let ea = (base as u32)
            .checked_add(offset)
            .ok_or(TrapErrorKind::OutOfBoundsMemoryAccess)? as usize;

        let end = ea
            .checked_add(len)
            .ok_or(TrapErrorKind::OutOfBoundsMemoryAccess)?;

        if end > self.data.len() {
            return Err(TrapErrorKind::OutOfBoundsMemoryAccess.into());
        }

        Ok(&mut self.data[ea..end])
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MemAddr(usize);

#[derive(Debug, Default)]
pub struct Memories(pub(crate) Vec<MemoryInstance>);

impl Memories {
    pub(super) fn alloc(&mut self, memtype: &MemType) -> MemAddr {
        let memsize = (memtype.0.min as usize) * WASM_MEM_PAGE_BYTE_SIZE;
        let mem = vec![0u8; memsize];
        self.0.push(MemoryInstance {
            memtype: memtype.clone(),
            data: mem,
        });
        MemAddr(self.0.len() - 1)
    }

    pub(super) fn get(&self, idx: MemAddr) -> &MemoryInstance {
        self.0
            .get(idx.0)
            .expect("memory address should be valid, only alloc creates them")
    }

    pub(super) fn get_mut(&mut self, idx: MemAddr) -> &mut MemoryInstance {
        self.0
            .get_mut(idx.0)
            .expect("memory address should be valid, only alloc creates them")
    }
}

/// Globals
#[derive(Debug, Clone, Copy)]
pub struct GlobalAddr(usize);

#[derive(Debug, Default)]
pub struct Globals(pub Vec<GlobalInstance>);

#[derive(Debug)]
pub struct GlobalInstance {
    pub globaltype: GlobalType,
    pub value: Value,
}

impl GlobalInstance {
    #[must_use]
    pub fn new(t: GlobalType, value: Value) -> Self {
        Self {
            globaltype: t,
            value,
        }
    }

    pub fn set(&mut self, val: Value) {
        assert_eq!(
            val.valtype(),
            self.globaltype.type_,
            "global value must match its declared type"
        );
        self.value = val;
    }
}

impl Globals {
    pub fn alloc(&mut self, t: GlobalType, v: Value) -> GlobalAddr {
        self.0.push(GlobalInstance::new(t, v));
        GlobalAddr(self.0.len() - 1)
    }

    #[must_use]
    pub fn get(&self, addr: GlobalAddr) -> &GlobalInstance {
        self.0
            .get(addr.0)
            .expect("global address should be valid, only alloc creates them")
    }

    #[must_use]
    pub fn get_mut(&mut self, addr: GlobalAddr) -> &mut GlobalInstance {
        self.0
            .get_mut(addr.0)
            .expect("global address should be valid, only alloc creates them")
    }
}

/// Tables
#[derive(Debug, Clone, Copy)]
pub struct TableAddr(usize);

#[derive(Debug, Default)]
pub struct Tables(pub Vec<TableInstance>);

#[derive(Debug)]
pub struct TableInstance {
    pub tabletype: TableType,
    pub refs: Vec<Ref>,
}

impl TableInstance {
    #[must_use]
    pub fn new(tabletype: TableType, refs: Vec<Ref>) -> Self {
        Self { tabletype, refs }
    }

    pub fn init(
        &mut self,
        dst: usize,
        src: usize,
        len: usize,
        elem_inst: &ElemInstance,
    ) -> result::Result<(), RuntimeError> {
        let dst_end = dst
            .checked_add(len)
            .filter(|&end| end <= self.refs.len())
            .ok_or(TrapErrorKind::OutOfBoundsTableAccess)?;

        let src_end = src
            .checked_add(len)
            .filter(|&end| end <= elem_inst.refs.len())
            .ok_or(TrapErrorKind::OutOfBoundsTableAccess)?;

        if len == 0 {
            return Ok(());
        }

        self.refs[dst..dst_end].copy_from_slice(&elem_inst.refs[src..src_end]);
        Ok(())
    }

    pub(super) fn grow(&mut self, inc: u32, val: Ref) -> Option<u32> {
        let len = self.refs.len();
        let new_len = match len.checked_add(inc as usize) {
            Some(n) => n,
            _ => return None,
        };

        if new_len > MAX_WASM_TABLE_LEN {
            return None;
        }

        if let Some(max_sz) = self.tabletype.limit.max
            && new_len > (max_sz as usize)
        {
            return None;
        }

        self.refs.resize(new_len, val);

        Some(len as u32)
    }

    pub(super) fn slice(&self, base: i32, len: usize) -> result::Result<&[Ref], RuntimeError> {
        let base = base as usize;
        let end = base
            .checked_add(len)
            .ok_or(TrapErrorKind::OutOfBoundsTableAccess)?;

        if end > self.refs.len() {
            return Err(TrapErrorKind::OutOfBoundsTableAccess.into());
        }

        Ok(&self.refs[base..end])
    }

    pub(super) fn slice_mut(
        &mut self,
        base: i32,
        len: usize,
    ) -> result::Result<&mut [Ref], RuntimeError> {
        let base = base as usize;

        let end = base
            .checked_add(len)
            .ok_or(TrapErrorKind::OutOfBoundsTableAccess)?;

        if end > self.refs.len() {
            return Err(TrapErrorKind::OutOfBoundsTableAccess.into());
        }

        Ok(&mut self.refs[base..end])
    }
}

impl Tables {
    pub fn alloc(&mut self, t: TableType, refs: Vec<Ref>) -> TableAddr {
        self.0.push(TableInstance::new(t, refs));
        TableAddr(self.0.len() - 1)
    }

    #[must_use]
    pub fn get(&self, addr: TableAddr) -> &TableInstance {
        self.0
            .get(addr.0)
            .expect("table address should be valid, only alloc creates them")
    }

    #[must_use]
    pub fn get_mut(&mut self, addr: TableAddr) -> &mut TableInstance {
        self.0
            .get_mut(addr.0)
            .expect("table address should be valid, only alloc creates them")
    }
}

/// Elements
#[derive(Debug, Clone, Copy)]
pub struct ElemAddr(usize);

#[derive(Debug, Default)]
pub struct Elements(pub Vec<ElemInstance>);

#[derive(Debug)]
pub struct ElemInstance {
    #[allow(dead_code)]
    elemtype: RefType,
    refs: Vec<Ref>,
    dropped: bool,
}

impl ElemInstance {
    #[must_use]
    pub fn new(elemtype: RefType, refs: Vec<Ref>) -> Self {
        Self {
            elemtype,
            refs,
            dropped: false,
        }
    }
}

impl Elements {
    pub fn alloc(&mut self, t: RefType, refs: Vec<Ref>) -> ElemAddr {
        self.0.push(ElemInstance::new(t, refs));
        ElemAddr(self.0.len() - 1)
    }

    #[must_use]
    pub fn get(&self, addr: ElemAddr) -> &ElemInstance {
        self.0
            .get(addr.0)
            .expect("element address should be valid, only alloc creates them")
    }

    #[must_use]
    pub fn get_mut(&mut self, addr: ElemAddr) -> &mut ElemInstance {
        self.0
            .get_mut(addr.0)
            .expect("element address should be valid, only alloc creates them")
    }

    pub fn drop(&mut self, addr: ElemAddr) {
        self.0[addr.0].refs.clear();
        self.0[addr.0].dropped = true;
    }
}

// Data
#[derive(Debug, Clone, Copy)]
pub struct DataAddr(usize);

#[derive(Debug, Default)]
pub struct Data(pub Vec<DataInstance>);

#[derive(Debug)]
pub struct DataInstance {
    data: Vec<u8>,
    dropped: bool,
}

impl DataInstance {
    #[must_use]
    pub fn new(data: Vec<u8>) -> Self {
        Self {
            data,
            dropped: false,
        }
    }
}

impl Data {
    pub fn alloc(&mut self, ds: &DataSegment) -> DataAddr {
        self.0.push(DataInstance::new(ds.data.clone()));
        DataAddr(self.0.len() - 1)
    }

    #[must_use]
    pub fn get(&self, addr: DataAddr) -> &DataInstance {
        self.0
            .get(addr.0)
            .expect("data address should be valid, only alloc creates them")
    }

    pub fn drop(&mut self, addr: DataAddr) {
        self.0[addr.0].data.clear();
        self.0[addr.0].dropped = true;
    }
}

// Functions
#[derive(Debug, Default)]
pub struct Functions(Vec<FuncInstance>);

impl Functions {
    pub fn alloc(
        &mut self,
        module: ModuleHandle,
        ftype: FuncType,
        code: &CodeEntry,
        typeidx: TypeIndex,
    ) -> FuncAddr {
        let locals = {
            let mut v = vec![];
            for l in code.locals.as_slice() {
                v.extend(repeat_n(l.valtype, l.count as usize));
            }
            v
        };
        let func = WasmFn {
            typeidx,
            locals,
            expr: code.body.clone(),
        };

        let funcinst = FuncInstance {
            ftype,
            module,
            body: FuncBody::Wasm(func),
        };

        self.0.push(funcinst);
        FuncAddr(self.0.len() - 1)
    }

    #[must_use]
    pub fn get(&self, addr: FuncAddr) -> &FuncInstance {
        self.0
            .get(addr.0)
            .expect("function address should be valid, only alloc creates them")
    }

    pub fn alloc_host(
        &mut self,
        module: ModuleHandle,
        ftype: FuncType,
        func: impl Fn(&[Value]) -> result::Result<Vec<Value>, RuntimeError> + 'static,
    ) -> FuncAddr {
        self.0.push(FuncInstance {
            ftype,
            module,
            body: FuncBody::Host(Box::new(func)),
        });
        FuncAddr(self.0.len() - 1)
    }
}

// Store
#[derive(Debug, Default)]
pub struct Store {
    pub functions: Functions,
    pub globals: Globals,
    pub tables: Tables,
    pub elements: Elements,
    pub memories: Memories,
    pub data: Data,
}
