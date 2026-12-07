use std::collections::HashSet;
use std::{error, fmt, result};

use sections::global::GlobalValidationError;
use sections::import::ImportValidationError;
use sections::memory::MemoryValidationError;
use sections::table::TableValidationError;

use crate::binary::module::Module;
use crate::binary::sections::element::ElementSegmentItems;
use crate::binary::sections::export::ExportDesc;
use crate::binary::sections::global::GlobalType;
use crate::binary::sections::import::ImportDesc;
use crate::binary::sections::memory::MemType;
use crate::binary::sections::table::TableType;
use crate::binary::types::{
    DataIndex, ElementIndex, FuncIndex, FuncType, GlobalIndex, MemIndex, RefType, TableIndex,
    TypeIndex, ValType,
};
use crate::instructions::Instruction;
use crate::limits::MAX_WASM_32BIT_MEMORY_PAGES;
use crate::validation::function::FunctionValidationError;
use crate::validation::sections::data::DataValidationError;
use crate::validation::sections::element::ElementValidationError;
use crate::validation::sections::export::ExportValidationError;
use crate::validation::sections::start::StartFunctionValidationError;

mod const_expr;
mod function;
mod instructions;
mod sections;
mod stack;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ValueType {
    I32,
    I64,
    F32,
    F64,
    V128,
    Ref(RefType),
    Unknown,
}

impl ValueType {
    fn is_num(&self) -> bool {
        matches!(self, Self::I32 | Self::I64 | Self::F32 | Self::F64)
    }

    fn is_vec(&self) -> bool {
        matches!(self, Self::V128)
    }

    fn is_ref(&self) -> bool {
        matches!(self, Self::Ref(_))
    }
}

impl From<&ValType> for ValueType {
    fn from(value: &ValType) -> Self {
        match value {
            ValType::Ref(rt) => Self::Ref(*rt),
            ValType::V128 => Self::V128,
            ValType::F64 => Self::F64,
            ValType::F32 => Self::F32,
            ValType::I64 => Self::I64,
            ValType::I32 => Self::I32,
        }
    }
}

impl From<ValType> for ValueType {
    fn from(value: ValType) -> Self {
        Self::from(&value)
    }
}

impl From<RefType> for ValueType {
    fn from(value: RefType) -> Self {
        Self::from(ValType::Ref(value))
    }
}

impl From<&GlobalType> for ValueType {
    fn from(value: &GlobalType) -> Self {
        Self::from(value.type_)
    }
}

impl fmt::Display for ValueType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::I32 => write!(f, "i32"),
            Self::I64 => write!(f, "i64"),
            Self::F32 => write!(f, "f32"),
            Self::F64 => write!(f, "f64"),
            Self::V128 => write!(f, "v128"),
            Self::Ref(RefType::Func) => write!(f, "ref.func"),
            Self::Ref(RefType::Extern) => write!(f, "ref.extern"),
            Self::Unknown => write!(f, "unknown"),
        }
    }
}

/// Validation Context
struct Context<'a> {
    /// Type section
    types: &'a [FuncType],

    /// Index spaces, imports first then this module
    funcs: Vec<TypeIndex>,
    tables: Vec<&'a TableType>,
    mems: Vec<&'a MemType>,
    globals: Vec<&'a GlobalType>,

    /// Indices that have been declared for target by ref.func
    refs: HashSet<FuncIndex>,

    /// Number of imported entries
    imported_funcs_count: usize,
    imported_tables_count: usize,
    imported_mems_count: usize,
    imported_globals_count: usize,
}

impl<'a> Context<'a> {
    fn new(module: &'a Module) -> Self {
        let imports = module.imports.as_deref().unwrap_or(&[]);

        let mut funcs = vec![];
        let mut tables = vec![];
        let mut mems = vec![];
        let mut globals = vec![];

        for import in imports {
            match &import.desc {
                ImportDesc::Func(idx) => funcs.push(*idx),
                ImportDesc::Table(tt) => tables.push(tt),
                ImportDesc::Mem(mt) => mems.push(mt),
                ImportDesc::Global(gt) => globals.push(gt),
            }
        }
        let imported_funcs_count = funcs.len();
        let imported_tables_count = tables.len();
        let imported_mems_count = mems.len();
        let imported_globals_count = globals.len();

        funcs.extend(module.functions.iter().flatten());
        tables.extend(module.tables.iter().flatten().map(|t| &t.tabletype));
        mems.extend(module.memories.iter().flatten());
        globals.extend(module.globals.iter().flatten().map(|g| &g.gt));

        Self {
            types: module.types.as_deref().unwrap_or_default(),
            funcs,
            tables,
            mems,
            globals,
            refs: collect_declared_function_refs(module),
            imported_funcs_count,
            imported_tables_count,
            imported_mems_count,
            imported_globals_count,
        }
    }

    fn type_at(&self, idx: TypeIndex) -> result::Result<&FuncType, IndexValidationError> {
        self.types
            .get(idx.as_usize())
            .ok_or_else(|| IndexValidationError::ty(idx, self.types.len()))
    }

    fn func_at(&self, idx: FuncIndex) -> result::Result<&FuncType, IndexValidationError> {
        let ti = self
            .funcs
            .get(idx.as_usize())
            .ok_or_else(|| IndexValidationError::function(idx, self.funcs.len()))?;

        self.type_at(*ti)
    }

    fn table_at(&self, idx: TableIndex) -> result::Result<&TableType, IndexValidationError> {
        self.tables
            .get(idx.as_usize())
            .copied()
            .ok_or_else(|| IndexValidationError::table(idx, self.tables.len()))
    }

    fn mem_at(&self, idx: MemIndex) -> result::Result<&MemType, IndexValidationError> {
        self.mems
            .get(idx.as_usize())
            .copied()
            .ok_or_else(|| IndexValidationError::memory(idx, self.mems.len()))
    }

    fn global_at(&self, idx: GlobalIndex) -> result::Result<&GlobalType, IndexValidationError> {
        self.globals
            .get(idx.as_usize())
            .copied()
            .ok_or_else(|| IndexValidationError::global(idx, self.globals.len()))
    }

    fn imported_global_at(
        &self,
        idx: GlobalIndex,
    ) -> result::Result<&GlobalType, IndexValidationError> {
        self.globals[..self.imported_globals_count]
            .get(idx.as_usize())
            .copied()
            .ok_or_else(|| IndexValidationError::global(idx, self.imported_globals_count))
    }
}

// Gather the indeices that have been declared for reference
fn collect_declared_function_refs(module: &Module) -> HashSet<FuncIndex> {
    // Scan exports, element segments and global, table initializers
    let mut refs: HashSet<FuncIndex> = HashSet::new();

    for e in &module.exports {
        if let ExportDesc::Func(idx) = e.desc {
            refs.insert(idx);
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

#[derive(Debug)]
#[non_exhaustive]
pub enum ValidationError {
    Table {
        index: usize,
        source: TableValidationError,
    },
    Memory {
        index: usize,
        source: MemoryValidationError,
    },
    Import {
        index: usize,
        source: ImportValidationError,
    },
    Global {
        index: usize,
        source: GlobalValidationError,
    },
    Function {
        index: usize,
        source: FunctionValidationError,
    },
    Element {
        index: usize,
        source: ElementValidationError,
    },
    Export {
        index: usize,
        source: ExportValidationError,
    },
    Data {
        index: usize,
        source: DataValidationError,
    },
    StartFunction(StartFunctionValidationError),
    FunctionCodeMismatch,
}

impl error::Error for ValidationError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match &self {
            Self::Function { index: _, source } => Some(source),
            Self::Table { index: _, source } => Some(source),
            Self::Memory { index: _, source } => Some(source),
            Self::Global { index: _, source } => Some(source),
            Self::Import { index: _, source } => Some(source),
            Self::Element { index: _, source } => Some(source),
            Self::Export { index: _, source } => Some(source),
            Self::Data { index: _, source } => Some(source),
            Self::StartFunction(e) => Some(e),
            Self::FunctionCodeMismatch => None,
        }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self {
            Self::Function { index, .. } => write!(f, "validating function at index {index}"),
            Self::Table { index, .. } => write!(f, "validating table at index {index}"),
            Self::Global { index, .. } => write!(f, "validating global at index {index}"),
            Self::Memory { index, .. } => write!(f, "validating memory at index {index}"),
            Self::Import { index, .. } => write!(f, "validating import at index {index}"),
            Self::Element { index, .. } => {
                write!(f, "validating element segment at index {index}")
            }
            Self::Data { index, .. } => {
                write!(f, "validating data segment at index {index}")
            }
            Self::Export { index, .. } => write!(f, "validating export at index {index}"),
            Self::StartFunction(_) => write!(f, "invalid start function"),
            Self::FunctionCodeMismatch => write!(f, "function and code section mismatch"),
        }
    }
}

/// Index Validation Error
#[derive(Debug)]
pub enum IndexSpace {
    Type,
    Function,
    Table,
    Memory,
    Global,
    Data,
    Element,
    Local,
}

impl fmt::Display for IndexSpace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Type => write!(f, "type"),
            Self::Function => write!(f, "function"),
            Self::Table => write!(f, "table"),
            Self::Memory => write!(f, "memory"),
            Self::Global => write!(f, "global"),
            Self::Data => write!(f, "data"),
            Self::Element => write!(f, "element"),
            Self::Local => write!(f, "local"),
        }
    }
}

#[derive(Debug)]
pub struct IndexValidationError {
    space: IndexSpace,
    index: usize,
    count: usize,
}

impl IndexValidationError {
    fn mint(space: IndexSpace, index: usize, count: usize) -> Self {
        #[cfg(feature = "debug-errors")]
        dbg_breakpoint::breakpoint_if_debugging();
        Self {
            space,
            index,
            count,
        }
    }

    fn data(index: DataIndex, count: usize) -> Self {
        Self::mint(IndexSpace::Data, index.as_usize(), count)
    }

    fn element(index: ElementIndex, count: usize) -> Self {
        Self::mint(IndexSpace::Element, index.as_usize(), count)
    }

    fn function(index: FuncIndex, count: usize) -> Self {
        Self::mint(IndexSpace::Function, index.as_usize(), count)
    }

    fn global(index: GlobalIndex, count: usize) -> Self {
        Self::mint(IndexSpace::Global, index.0 as usize, count)
    }

    fn local(index: u32, count: usize) -> Self {
        Self::mint(IndexSpace::Local, index as usize, count)
    }

    fn memory(index: MemIndex, count: usize) -> Self {
        Self::mint(IndexSpace::Memory, index.0 as usize, count)
    }

    fn table(index: TableIndex, count: usize) -> Self {
        Self::mint(IndexSpace::Table, index.as_usize(), count)
    }

    fn ty(index: TypeIndex, count: usize) -> Self {
        Self::mint(IndexSpace::Type, index.as_usize(), count)
    }
}

impl error::Error for IndexValidationError {}
impl fmt::Display for IndexValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} index {} out of range ({} available)",
            self.space, self.index, self.count
        )
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub enum LimitValidationError {
    MinExceedsMax(u32, u32),
    MinExceedsRange { min: u32, limit: u32 },
    MaxExceedsRange { max: u32, limit: u32 },
}

impl error::Error for LimitValidationError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        None
    }
}

impl fmt::Display for LimitValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MinExceedsMax(min, max) => write!(f, "limit min ({min}) exceeds max ({max})"),
            Self::MinExceedsRange { min, limit } => {
                write!(f, "limit min ({min}) exceeds allowed max ({limit})")
            }
            Self::MaxExceedsRange { max, limit } => {
                write!(f, "limit max ({max}) exceeds allowed max ({limit})")
            }
        }
    }
}

#[derive(Debug)]
pub struct CtrlFrame {
    opcode: Instruction,
    start_types: Vec<ValueType>,
    end_types: Vec<ValueType>,
    height: usize,
    unreachable: bool,
}

#[derive(Debug, Default)]
struct Validator {
    vals: Vec<ValueType>,
    ctrls: Vec<CtrlFrame>,
}

impl Validator {
    /// Returns the function type at the given type index (not function index)
    fn type_at(module: &Module, idx: TypeIndex) -> result::Result<&FuncType, IndexValidationError> {
        module
            .types
            .as_ref()
            .and_then(|types| types.get(idx.as_usize()))
            .ok_or_else(|| IndexValidationError::ty(idx, module.type_count()))
    }

    /// Returns the type for an idx in the Function Section.
    // TODO cache the function index array with imports at the module level
    fn func_type_at(
        module: &Module,
        func_idx: FuncIndex,
    ) -> result::Result<&FuncType, IndexValidationError> {
        let imported = module
            .imports
            .iter()
            .flatten()
            .filter_map(|i| match i.desc {
                ImportDesc::Func(idx) => Some(idx),
                _ => None,
            });
        let defined = module.functions.iter().flatten().copied();

        let type_idx = imported
            .chain(defined)
            .nth(func_idx.as_usize())
            .ok_or_else(|| IndexValidationError::function(func_idx, module.func_count()))?;

        Self::type_at(module, type_idx)
    }

    /// Returns the table type at the given index
    // TODO cache the function index array with imports at the module level
    fn table_type_at(
        module: &Module,
        idx: TableIndex,
    ) -> result::Result<&TableType, IndexValidationError> {
        let imported = module
            .imports
            .iter()
            .flatten()
            .filter_map(|i| match &i.desc {
                ImportDesc::Table(table_type) => Some(table_type),
                _ => None,
            });
        let defined = module.tables.iter().flatten().map(|t| &t.tabletype);

        imported
            .chain(defined)
            .nth(idx.as_usize())
            .ok_or_else(|| IndexValidationError::table(idx, module.table_count()))
    }

    /// Returns the global type at the given index
    // TODO cache the function index array with imports at the module level
    fn global_type_at(
        module: &Module,
        idx: GlobalIndex,
    ) -> result::Result<&GlobalType, IndexValidationError> {
        let imported = module
            .imports
            .iter()
            .flatten()
            .filter_map(|i| match &i.desc {
                ImportDesc::Global(global_type) => Some(global_type),
                _ => None,
            });

        let defined = module.globals.iter().flatten().map(|g| &g.gt);

        imported
            .chain(defined)
            .nth(idx.0 as usize)
            .ok_or_else(|| IndexValidationError::global(idx, module.global_count()))
    }

    fn mem_type_at(
        module: &Module,
        mem_idx: MemIndex,
    ) -> result::Result<&MemType, IndexValidationError> {
        let imported = module
            .imports
            .iter()
            .flatten()
            .filter_map(|i| match &i.desc {
                ImportDesc::Mem(mem_type) => Some(mem_type),
                _ => None,
            });
        let defined = module.memories.iter().flatten();

        imported
            .chain(defined)
            .nth(mem_idx.0 as usize)
            .ok_or_else(|| IndexValidationError::memory(mem_idx, module.memory_count()))
    }

    fn validate_memory_limit(memtype: &MemType) -> result::Result<(), LimitValidationError> {
        let l = &memtype.0;
        if l.min > MAX_WASM_32BIT_MEMORY_PAGES {
            return Err(LimitValidationError::MinExceedsRange {
                min: l.min,
                limit: MAX_WASM_32BIT_MEMORY_PAGES,
            });
        }
        if let Some(max) = l.max {
            if max > MAX_WASM_32BIT_MEMORY_PAGES {
                return Err(LimitValidationError::MaxExceedsRange {
                    max,
                    limit: MAX_WASM_32BIT_MEMORY_PAGES,
                });
            }
            if l.min > max {
                return Err(LimitValidationError::MinExceedsMax(l.min, max));
            }
        }
        Ok(())
    }

    fn validate_module(module: &Module) -> result::Result<(), ValidationError> {
        let ctx = Context::new(module);

        sections::table::validate(&ctx, module)?;
        sections::memory::validate(&ctx, module)?;
        sections::element::validate(&ctx, module)?;
        sections::import::validate(&ctx, module)?;
        sections::data::validate(&ctx, module)?;
        sections::global::validate(&ctx, module)?;
        sections::export::validate(&ctx, module)?;
        sections::start::validate(&ctx, module)?;
        function::validate(&ctx, module)?;
        Ok(())
    }
}

pub fn validate_module(module: &Module) -> result::Result<(), ValidationError> {
    Validator::validate_module(module)
}
