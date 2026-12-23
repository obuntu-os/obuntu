//! SPIR-V 1.5 module builder shared by the MSL compiler and AIR translator.
//!
//! Features:
//! - Automatic deduplication of capabilities, extensions, types, constants,
//!   and bindless descriptor array variables.
//! - Automatic hoisting of `Function`-storage `OpVariable` declarations to the
//!   entry block of the current function (required by SPIR-V validation).
//! - Built-in helpers for the unified Metal-on-Vulkan ABI (`PushData` +
//!   `PhysicalStorageBuffer64` + `gpu::heap()` bindless descriptor set 0).

#![allow(dead_code)]

use super::abi::{ARG_TABLE_BUFS_OFF, ARG_TABLE_SAMPS_OFF, ARG_TABLE_TEXS_OFF};
use super::gpu::{B_SAMPLED, B_SAMPLER, B_STEXEL, B_STORAGE, B_UTEXEL};
use std::collections::{BTreeSet, HashMap};

// ---- SPIR-V opcodes ----
pub const OP_NOP: u32 = 0;
pub const OP_UNDEF: u32 = 1;
pub const OP_EXT_INST_IMPORT: u32 = 11;
pub const OP_EXT_INST: u32 = 12;
pub const OP_MEMORY_MODEL: u32 = 14;
pub const OP_ENTRY_POINT: u32 = 15;
pub const OP_EXECUTION_MODE: u32 = 16;
pub const OP_CAPABILITY: u32 = 17;
pub const OP_EXTENSION: u32 = 10;
pub const OP_TYPE_VOID: u32 = 19;
pub const OP_TYPE_BOOL: u32 = 20;
pub const OP_TYPE_INT: u32 = 21;
pub const OP_TYPE_FLOAT: u32 = 22;
pub const OP_TYPE_VECTOR: u32 = 23;
pub const OP_TYPE_MATRIX: u32 = 24;
pub const OP_TYPE_IMAGE: u32 = 25;
pub const OP_TYPE_SAMPLER: u32 = 26;
pub const OP_TYPE_SAMPLED_IMAGE: u32 = 27;
pub const OP_TYPE_ARRAY: u32 = 28;
pub const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
pub const OP_TYPE_STRUCT: u32 = 30;
pub const OP_TYPE_POINTER: u32 = 32;
pub const OP_TYPE_FUNCTION: u32 = 33;
pub const OP_CONSTANT_TRUE: u32 = 41;
pub const OP_CONSTANT_FALSE: u32 = 42;
pub const OP_CONSTANT: u32 = 43;
pub const OP_CONSTANT_COMPOSITE: u32 = 44;
pub const OP_CONSTANT_NULL: u32 = 46;
pub const OP_SPEC_CONSTANT: u32 = 50;
pub const OP_EXECUTION_MODE_ID: u32 = 331;
pub const EM_LOCAL_SIZE_ID: u32 = 38;
pub const DEC_SPEC_ID: u32 = 1;
pub const OP_FUNCTION: u32 = 54;
pub const OP_FUNCTION_PARAMETER: u32 = 55;
pub const OP_FUNCTION_END: u32 = 56;
pub const OP_FUNCTION_CALL: u32 = 57;
pub const OP_VARIABLE: u32 = 59;
pub const OP_IMAGE_TEXEL_POINTER: u32 = 60;
pub const OP_LOAD: u32 = 61;
pub const OP_STORE: u32 = 62;
pub const OP_COPY_MEMORY: u32 = 63;
pub const OP_ACCESS_CHAIN: u32 = 65;
pub const OP_IN_BOUNDS_ACCESS_CHAIN: u32 = 66;
pub const OP_PTR_ACCESS_CHAIN: u32 = 67;
pub const OP_DECORATE: u32 = 71;
pub const OP_MEMBER_DECORATE: u32 = 72;
pub const OP_VECTOR_EXTRACT_DYNAMIC: u32 = 77;
pub const OP_VECTOR_INSERT_DYNAMIC: u32 = 78;
pub const OP_VECTOR_SHUFFLE: u32 = 79;
pub const OP_COMPOSITE_CONSTRUCT: u32 = 80;
pub const OP_COMPOSITE_EXTRACT: u32 = 81;
pub const OP_COMPOSITE_INSERT: u32 = 82;
pub const OP_COPY_OBJECT: u32 = 83;
pub const OP_TRANSPOSE: u32 = 84;
pub const OP_SAMPLED_IMAGE: u32 = 86;
pub const OP_IMAGE_SAMPLE_IMPLICIT_LOD: u32 = 87;
pub const OP_IMAGE_SAMPLE_EXPLICIT_LOD: u32 = 88;
pub const OP_IMAGE_SAMPLE_DREF_IMPLICIT_LOD: u32 = 89;
pub const OP_IMAGE_SAMPLE_DREF_EXPLICIT_LOD: u32 = 90;
pub const OP_IMAGE_FETCH: u32 = 95;
pub const OP_IMAGE_GATHER: u32 = 96;
pub const OP_IMAGE_DREF_GATHER: u32 = 97;
pub const OP_IMAGE_READ: u32 = 98;
pub const OP_IMAGE_WRITE: u32 = 99;
pub const OP_IMAGE: u32 = 100;
pub const OP_IMAGE_QUERY_SIZE_LOD: u32 = 103;
pub const OP_IMAGE_QUERY_SIZE: u32 = 104;
pub const OP_IMAGE_QUERY_LOD: u32 = 105;
pub const OP_IMAGE_QUERY_LEVELS: u32 = 106;
pub const OP_IMAGE_QUERY_SAMPLES: u32 = 107;
pub const OP_CONVERT_F_TO_U: u32 = 109;
pub const OP_CONVERT_F_TO_S: u32 = 110;
pub const OP_CONVERT_S_TO_F: u32 = 111;
pub const OP_CONVERT_U_TO_F: u32 = 112;
pub const OP_U_CONVERT: u32 = 113;
pub const OP_S_CONVERT: u32 = 114;
pub const OP_F_CONVERT: u32 = 115;
pub const OP_CONVERT_PTR_TO_U: u32 = 117;
pub const OP_CONVERT_U_TO_PTR: u32 = 120;
pub const OP_BITCAST: u32 = 124;
pub const OP_SNEGATE: u32 = 126;
pub const OP_FNEGATE: u32 = 127;
pub const OP_IADD: u32 = 128;
pub const OP_FADD: u32 = 129;
pub const OP_ISUB: u32 = 130;
pub const OP_FSUB: u32 = 131;
pub const OP_IMUL: u32 = 132;
pub const OP_FMUL: u32 = 133;
pub const OP_UDIV: u32 = 134;
pub const OP_SDIV: u32 = 135;
pub const OP_FDIV: u32 = 136;
pub const OP_UMOD: u32 = 137;
pub const OP_SREM: u32 = 138;
pub const OP_SMOD: u32 = 139;
pub const OP_FREM: u32 = 140;
pub const OP_FMOD: u32 = 141;
pub const OP_VECTOR_TIMES_SCALAR: u32 = 142;
pub const OP_MATRIX_TIMES_SCALAR: u32 = 143;
pub const OP_VECTOR_TIMES_MATRIX: u32 = 144;
pub const OP_MATRIX_TIMES_VECTOR: u32 = 145;
pub const OP_MATRIX_TIMES_MATRIX: u32 = 146;
pub const OP_OUTER_PRODUCT: u32 = 147;
pub const OP_DOT: u32 = 148;
pub const OP_ANY: u32 = 154;
pub const OP_ALL: u32 = 155;
pub const OP_IS_NAN: u32 = 156;
pub const OP_IS_INF: u32 = 157;
pub const OP_LOGICAL_EQUAL: u32 = 164;
pub const OP_LOGICAL_NOT_EQUAL: u32 = 165;
pub const OP_LOGICAL_OR: u32 = 166;
pub const OP_LOGICAL_AND: u32 = 167;
pub const OP_LOGICAL_NOT: u32 = 168;
pub const OP_SELECT: u32 = 169;
pub const OP_IEQUAL: u32 = 170;
pub const OP_INOT_EQUAL: u32 = 171;
pub const OP_UGREATER_THAN: u32 = 172;
pub const OP_SGREATER_THAN: u32 = 173;
pub const OP_UGREATER_THAN_EQUAL: u32 = 174;
pub const OP_SGREATER_THAN_EQUAL: u32 = 175;
pub const OP_ULESS_THAN: u32 = 176;
pub const OP_SLESS_THAN: u32 = 177;
pub const OP_ULESS_THAN_EQUAL: u32 = 178;
pub const OP_SLESS_THAN_EQUAL: u32 = 179;
pub const OP_FORD_EQUAL: u32 = 180;
pub const OP_FUNORD_EQUAL: u32 = 181;
pub const OP_FORD_NOT_EQUAL: u32 = 182;
pub const OP_FUNORD_NOT_EQUAL: u32 = 183;
pub const OP_FORD_LESS_THAN: u32 = 184;
pub const OP_FUNORD_LESS_THAN: u32 = 185;
pub const OP_FORD_GREATER_THAN: u32 = 186;
pub const OP_FUNORD_GREATER_THAN: u32 = 187;
pub const OP_FORD_LESS_THAN_EQUAL: u32 = 188;
pub const OP_FUNORD_LESS_THAN_EQUAL: u32 = 189;
pub const OP_FORD_GREATER_THAN_EQUAL: u32 = 190;
pub const OP_FUNORD_GREATER_THAN_EQUAL: u32 = 191;
pub const OP_SHIFT_RIGHT_LOGICAL: u32 = 194;
pub const OP_SHIFT_RIGHT_ARITHMETIC: u32 = 195;
pub const OP_SHIFT_LEFT_LOGICAL: u32 = 196;
pub const OP_BITWISE_OR: u32 = 197;
pub const OP_BITWISE_XOR: u32 = 198;
pub const OP_BITWISE_AND: u32 = 199;
pub const OP_NOT: u32 = 200;
pub const OP_BIT_FIELD_INSERT: u32 = 201;
pub const OP_BIT_FIELD_S_EXTRACT: u32 = 202;
pub const OP_BIT_FIELD_U_EXTRACT: u32 = 203;
pub const OP_BIT_REVERSE: u32 = 204;
pub const OP_BIT_COUNT: u32 = 205;
pub const OP_DPDX: u32 = 207;
pub const OP_DPDY: u32 = 208;
pub const OP_FWIDTH: u32 = 209;
pub const OP_CONTROL_BARRIER: u32 = 224;
pub const OP_MEMORY_BARRIER: u32 = 225;
pub const OP_ATOMIC_LOAD: u32 = 227;
pub const OP_ATOMIC_STORE: u32 = 228;
pub const OP_ATOMIC_EXCHANGE: u32 = 229;
pub const OP_ATOMIC_COMPARE_EXCHANGE: u32 = 230;
pub const OP_ATOMIC_IADD: u32 = 234;
pub const OP_ATOMIC_ISUB: u32 = 235;
pub const OP_ATOMIC_SMIN: u32 = 236;
pub const OP_ATOMIC_UMIN: u32 = 237;
pub const OP_ATOMIC_SMAX: u32 = 238;
pub const OP_ATOMIC_UMAX: u32 = 239;
pub const OP_ATOMIC_AND: u32 = 240;
pub const OP_ATOMIC_OR: u32 = 241;
pub const OP_ATOMIC_XOR: u32 = 242;
pub const OP_PHI: u32 = 245;
pub const OP_LOOP_MERGE: u32 = 246;
pub const OP_SELECTION_MERGE: u32 = 247;
pub const OP_LABEL: u32 = 248;
pub const OP_BRANCH: u32 = 249;
pub const OP_BRANCH_CONDITIONAL: u32 = 250;
pub const OP_SWITCH: u32 = 251;
pub const OP_KILL: u32 = 252;
pub const OP_RETURN: u32 = 253;
pub const OP_RETURN_VALUE: u32 = 254;
pub const OP_UNREACHABLE: u32 = 255;
pub const OP_GROUP_NON_UNIFORM_ELECT: u32 = 333;
pub const OP_GROUP_NON_UNIFORM_ALL: u32 = 334;
pub const OP_GROUP_NON_UNIFORM_ANY: u32 = 335;
pub const OP_GROUP_NON_UNIFORM_BROADCAST: u32 = 337;
pub const OP_GROUP_NON_UNIFORM_BROADCAST_FIRST: u32 = 338;
pub const OP_GROUP_NON_UNIFORM_BALLOT: u32 = 339;
pub const OP_GROUP_NON_UNIFORM_SHUFFLE: u32 = 345;
pub const OP_GROUP_NON_UNIFORM_SHUFFLE_XOR: u32 = 346;
pub const OP_GROUP_NON_UNIFORM_SHUFFLE_UP: u32 = 347;
pub const OP_GROUP_NON_UNIFORM_SHUFFLE_DOWN: u32 = 348;
pub const OP_GROUP_NON_UNIFORM_IADD: u32 = 349;
pub const OP_GROUP_NON_UNIFORM_FADD: u32 = 350;
pub const OP_GROUP_NON_UNIFORM_IMUL: u32 = 351;
pub const OP_GROUP_NON_UNIFORM_FMUL: u32 = 352;
pub const OP_GROUP_NON_UNIFORM_SMIN: u32 = 353;
pub const OP_GROUP_NON_UNIFORM_UMIN: u32 = 354;
pub const OP_GROUP_NON_UNIFORM_FMIN: u32 = 355;
pub const OP_GROUP_NON_UNIFORM_SMAX: u32 = 356;
pub const OP_GROUP_NON_UNIFORM_UMAX: u32 = 357;
pub const OP_GROUP_NON_UNIFORM_FMAX: u32 = 358;
pub const OP_GROUP_NON_UNIFORM_BITWISE_AND: u32 = 359;
pub const OP_GROUP_NON_UNIFORM_BITWISE_OR: u32 = 360;
pub const OP_GROUP_NON_UNIFORM_BITWISE_XOR: u32 = 361;
pub const OP_GROUP_NON_UNIFORM_QUAD_BROADCAST: u32 = 365;
pub const OP_GROUP_NON_UNIFORM_QUAD_SWAP: u32 = 366;
pub const OP_ATOMIC_FADD_EXT: u32 = 6035;

// ---- Capabilities ----
pub const CAP_MATRIX: u32 = 0;
pub const CAP_SHADER: u32 = 1;
pub const CAP_FLOAT16: u32 = 9;
pub const CAP_FLOAT64: u32 = 10;
pub const CAP_INT64: u32 = 11;
pub const CAP_INT16: u32 = 22;
pub const CAP_CLIP_DISTANCE: u32 = 32;
pub const CAP_INT8: u32 = 39;
pub const CAP_IMAGE_QUERY: u32 = 50;
pub const CAP_DERIVATIVE_CONTROL: u32 = 51;
pub const CAP_IMAGE_BUFFER: u32 = 43;
pub const CAP_STORAGE_IMAGE_READ_WITHOUT_FORMAT: u32 = 55;
pub const CAP_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT: u32 = 56;
pub const CAP_MULTI_VIEWPORT: u32 = 57;
pub const CAP_GROUP_NON_UNIFORM: u32 = 61;
pub const CAP_GROUP_NON_UNIFORM_VOTE: u32 = 62;
pub const CAP_GROUP_NON_UNIFORM_ARITHMETIC: u32 = 63;
pub const CAP_GROUP_NON_UNIFORM_BALLOT: u32 = 64;
pub const CAP_GROUP_NON_UNIFORM_SHUFFLE: u32 = 65;
pub const CAP_GROUP_NON_UNIFORM_SHUFFLE_RELATIVE: u32 = 66;
pub const CAP_GROUP_NON_UNIFORM_QUAD: u32 = 68;
pub const CAP_SHADER_LAYER: u32 = 69;
pub const CAP_SHADER_VIEWPORT_INDEX: u32 = 70;
pub const CAP_SHADER_NON_UNIFORM: u32 = 5301;
pub const CAP_RUNTIME_DESCRIPTOR_ARRAY: u32 = 5302;
pub const CAP_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING: u32 = 5304;
pub const CAP_STORAGE_IMAGE_ARRAY_NON_UNIFORM_INDEXING: u32 = 5305;
pub const CAP_PHYSICAL_STORAGE_BUFFER_ADDRESSES: u32 = 5347;
pub const CAP_DRAW_PARAMETERS: u32 = 4427;
pub const CAP_STORAGE_BUFFER_16BIT_ACCESS: u32 = 4433;
pub const CAP_STORAGE_BUFFER_8BIT_ACCESS: u32 = 4448;
pub const CAP_ATOMIC_FLOAT32_ADD_EXT: u32 = 6033;

// ---- Storage Classes ----
pub const SC_UNIFORM_CONSTANT: u32 = 0;
pub const SC_INPUT: u32 = 1;
pub const SC_UNIFORM: u32 = 2;
pub const SC_OUTPUT: u32 = 3;
pub const SC_WORKGROUP: u32 = 4;
pub const SC_PRIVATE: u32 = 6;
pub const SC_FUNCTION: u32 = 7;
pub const SC_PUSH_CONSTANT: u32 = 9;
pub const SC_IMAGE: u32 = 11;
pub const SC_STORAGE_BUFFER: u32 = 12;
pub const SC_PHYSICAL_STORAGE_BUFFER: u32 = 5349;

// ---- Decorations ----
pub const DEC_BLOCK: u32 = 2;
pub const DEC_BUFFER_BLOCK: u32 = 3;
pub const DEC_ROW_MAJOR: u32 = 4;
pub const DEC_COL_MAJOR: u32 = 5;
pub const DEC_ARRAY_STRIDE: u32 = 6;
pub const DEC_MATRIX_STRIDE: u32 = 7;
pub const DEC_BUILTIN: u32 = 11;
pub const DEC_NO_PERSPECTIVE: u32 = 13;
pub const DEC_FLAT: u32 = 14;
pub const DEC_CENTROID: u32 = 16;
pub const DEC_SAMPLE: u32 = 17;
pub const DEC_LOCATION: u32 = 30;
pub const DEC_BINDING: u32 = 33;
pub const DEC_DESCRIPTOR_SET: u32 = 34;
pub const DEC_OFFSET: u32 = 35;
pub const DEC_NON_UNIFORM: u32 = 5300;

// ---- BuiltIns ----
pub const BI_POSITION: u32 = 0;
pub const BI_POINT_SIZE: u32 = 1;
pub const BI_CLIP_DISTANCE: u32 = 3;
pub const BI_VERTEX_INDEX: u32 = 42;
pub const BI_INSTANCE_INDEX: u32 = 43;
pub const BI_FRAG_COORD: u32 = 15;
pub const BI_POINT_COORD: u32 = 16;
pub const BI_FRONT_FACING: u32 = 17;
pub const BI_SAMPLE_ID: u32 = 18;
pub const BI_SAMPLE_POSITION: u32 = 19;
pub const BI_SAMPLE_MASK: u32 = 20;
pub const BI_FRAG_DEPTH: u32 = 22;
pub const BI_NUM_WORKGROUPS: u32 = 24;
pub const BI_WORKGROUP_SIZE: u32 = 25;
pub const BI_WORKGROUP_ID: u32 = 26;
pub const BI_LOCAL_INVOCATION_ID: u32 = 27;
pub const BI_GLOBAL_INVOCATION_ID: u32 = 28;
pub const BI_LOCAL_INVOCATION_INDEX: u32 = 29;
pub const BI_PRIMITIVE_ID: u32 = 7;
pub const BI_LAYER: u32 = 9;
pub const BI_VIEWPORT_INDEX: u32 = 10;
pub const BI_SUBGROUP_SIZE: u32 = 36;
pub const BI_SUBGROUP_LOCAL_INVOCATION_ID: u32 = 41;
pub const BI_SUBGROUP_ID: u32 = 40;
pub const BI_BASE_VERTEX: u32 = 4424;
pub const BI_BASE_INSTANCE: u32 = 4425;

// ---- Execution Modes ----
pub const EM_ORIGIN_UPPER_LEFT: u32 = 7;
pub const EM_DEPTH_REPLACING: u32 = 12;
pub const EM_DEPTH_GREATER: u32 = 14;
pub const EM_DEPTH_LESS: u32 = 15;
pub const EM_LOCAL_SIZE: u32 = 17;

// ---- GLSL.std.450 opcodes ----
pub const GLSL_ROUND: u32 = 1;
pub const GLSL_ROUND_EVEN: u32 = 2;
pub const GLSL_TRUNC: u32 = 3;
pub const GLSL_FABS: u32 = 4;
pub const GLSL_SABS: u32 = 5;
pub const GLSL_FSIGN: u32 = 6;
pub const GLSL_SSIGN: u32 = 7;
pub const GLSL_FLOOR: u32 = 8;
pub const GLSL_CEIL: u32 = 9;
pub const GLSL_FRACT: u32 = 10;
pub const GLSL_RADIANS: u32 = 11;
pub const GLSL_DEGREES: u32 = 12;
pub const GLSL_SIN: u32 = 13;
pub const GLSL_COS: u32 = 14;
pub const GLSL_TAN: u32 = 15;
pub const GLSL_ASIN: u32 = 16;
pub const GLSL_ACOS: u32 = 17;
pub const GLSL_ATAN: u32 = 18;
pub const GLSL_SINH: u32 = 19;
pub const GLSL_COSH: u32 = 20;
pub const GLSL_TANH: u32 = 21;
pub const GLSL_ASINH: u32 = 22;
pub const GLSL_ACOSH: u32 = 23;
pub const GLSL_ATANH: u32 = 24;
pub const GLSL_ATAN2: u32 = 25;
pub const GLSL_POW: u32 = 26;
pub const GLSL_EXP: u32 = 27;
pub const GLSL_LOG: u32 = 28;
pub const GLSL_EXP2: u32 = 29;
pub const GLSL_LOG2: u32 = 30;
pub const GLSL_SQRT: u32 = 31;
pub const GLSL_INV_SQRT: u32 = 32;
pub const GLSL_DETERMINANT: u32 = 33;
pub const GLSL_MATRIX_INVERSE: u32 = 34;
pub const GLSL_FMIN: u32 = 37;
pub const GLSL_UMIN: u32 = 38;
pub const GLSL_SMIN: u32 = 39;
pub const GLSL_FMAX: u32 = 40;
pub const GLSL_UMAX: u32 = 41;
pub const GLSL_SMAX: u32 = 42;
pub const GLSL_FCLAMP: u32 = 43;
pub const GLSL_UCLAMP: u32 = 44;
pub const GLSL_SCLAMP: u32 = 45;
pub const GLSL_FMIX: u32 = 46;
pub const GLSL_STEP: u32 = 48;
pub const GLSL_SMOOTHSTEP: u32 = 49;
pub const GLSL_FMA: u32 = 50;
pub const GLSL_LDEXP: u32 = 53;
pub const GLSL_PACK_SNORM4X8: u32 = 54;
pub const GLSL_PACK_UNORM4X8: u32 = 55;
pub const GLSL_PACK_SNORM2X16: u32 = 56;
pub const GLSL_PACK_UNORM2X16: u32 = 57;
pub const GLSL_PACK_HALF2X16: u32 = 58;
pub const GLSL_UNPACK_SNORM4X8: u32 = 63;
pub const GLSL_UNPACK_UNORM4X8: u32 = 64;
pub const GLSL_UNPACK_SNORM2X16: u32 = 61;
pub const GLSL_UNPACK_UNORM2X16: u32 = 62;
pub const GLSL_UNPACK_HALF2X16: u32 = 60;
pub const GLSL_LENGTH: u32 = 66;
pub const GLSL_DISTANCE: u32 = 67;
pub const GLSL_CROSS: u32 = 68;
pub const GLSL_NORMALIZE: u32 = 69;
pub const GLSL_FACEFORWARD: u32 = 70;
pub const GLSL_REFLECT: u32 = 71;
pub const GLSL_REFRACT: u32 = 72;
pub const GLSL_FIND_ILSB: u32 = 73;
pub const GLSL_FIND_SMSB: u32 = 74;
pub const GLSL_FIND_UMSB: u32 = 75;
pub const GLSL_NMIN: u32 = 79;
pub const GLSL_NMAX: u32 = 80;
pub const GLSL_NCLAMP: u32 = 81;

// ---- Image Dimensions ----
pub const DIM_1D: u32 = 0;
pub const DIM_2D: u32 = 1;
pub const DIM_3D: u32 = 2;
pub const DIM_CUBE: u32 = 3;
pub const DIM_BUFFER: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TyKey {
    Void,
    Bool,
    Int(u32, u32),
    Float(u32),
    Vec(u32, u32),
    Mat(u32, u32),
    Array(u32, u32, Option<u32>),
    RuntimeArray(u32, Option<u32>),
    Ptr(u32, u32),
    Fn(u32, Vec<u32>),
    Image(u32, u32, u32, u32, u32, u32, u32),
    Sampler,
    SampledImage(u32),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ConstKey {
    Bool(bool),
    Scalar(u32, Vec<u32>),
    Comp(u32, Vec<u32>),
    Null(u32),
}

/// Deduplicated SPIR-V 1.5 module builder.
pub struct SpvBuilder {
    pub next_id: u32,
    pub version: u32,
    pub physical_storage: bool,
    caps: BTreeSet<u32>,
    exts: BTreeSet<String>,
    glsl_ext: Option<u32>,
    entry_points: Vec<Vec<u32>>,
    exec_modes: Vec<u32>,
    annot: Vec<u32>,
    types: Vec<u32>,
    globals: Vec<u32>,
    funcs: Vec<u32>,

    // Current function buffers (flushed on end_fn)
    in_fn: bool,
    cur_fn_header: Vec<u32>,
    cur_fn_entry_label: Option<u32>,
    cur_fn_vars: Vec<u32>,
    cur_fn_body: Vec<u32>,
    /// True after a terminator until the next `label(...)`.
    pub block_terminated: bool,

    ty_cache: HashMap<TyKey, u32>,
    named_structs: HashMap<String, u32>,
    const_cache: HashMap<ConstKey, u32>,
    /// Global variables touched by the entry point (needed for SPIR-V 1.4+ OpEntryPoint interface).
    pub interface_vars: Vec<u32>,
    /// Cached PushData global variable & struct type.
    push_var: Option<(u32, u32)>,
    /// Cached bindless array globals: (binding, image_ty_or_0) -> (var_id, ptr_elem_ty)
    bindless_vars: HashMap<(u32, u32), (u32, u32)>,
}

impl SpvBuilder {
    pub fn new(physical_storage: bool) -> Self {
        let mut b = Self {
            next_id: 1,
            version: if physical_storage { 0x0001_0500 } else { 0x0001_0000 },
            physical_storage,
            caps: BTreeSet::new(),
            exts: BTreeSet::new(),
            glsl_ext: None,
            entry_points: Vec::new(),
            exec_modes: Vec::new(),
            annot: Vec::new(),
            types: Vec::new(),
            globals: Vec::new(),
            funcs: Vec::new(),
            in_fn: false,
            cur_fn_header: Vec::new(),
            cur_fn_entry_label: None,
            cur_fn_vars: Vec::new(),
            cur_fn_body: Vec::new(),
            block_terminated: false,
            ty_cache: HashMap::new(),
            named_structs: HashMap::new(),
            const_cache: HashMap::new(),
            interface_vars: Vec::new(),
            push_var: None,
            bindless_vars: HashMap::new(),
        };
        b.cap(CAP_SHADER);
        if physical_storage {
            b.cap(CAP_PHYSICAL_STORAGE_BUFFER_ADDRESSES);
            b.cap(CAP_INT64);
        }
        b
    }

    pub fn id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn cap(&mut self, c: u32) {
        self.caps.insert(c);
    }

    pub fn ext(&mut self, name: &str) {
        self.exts.insert(name.to_string());
    }

    pub fn glsl(&mut self) -> u32 {
        if let Some(id) = self.glsl_ext {
            return id;
        }
        let id = self.id();
        self.glsl_ext = Some(id);
        id
    }

    fn emit_raw(dst: &mut Vec<u32>, op: u32, rty: Option<u32>, res: Option<u32>, ops: &[u32]) {
        let n = 1 + u32::from(rty.is_some()) + u32::from(res.is_some()) + ops.len() as u32;
        dst.push((n << 16) | op);
        if let Some(t) = rty {
            dst.push(t);
        }
        if let Some(r) = res {
            dst.push(r);
        }
        dst.extend_from_slice(ops);
    }

    pub fn decorate(&mut self, target: u32, dec: u32, extra: &[u32]) {
        let mut ops = Vec::with_capacity(2 + extra.len());
        ops.push(target);
        ops.push(dec);
        ops.extend_from_slice(extra);
        Self::emit_raw(&mut self.annot, OP_DECORATE, None, None, &ops);
    }

    pub fn member_decorate(&mut self, st: u32, idx: u32, dec: u32, extra: &[u32]) {
        let mut ops = Vec::with_capacity(3 + extra.len());
        ops.push(st);
        ops.push(idx);
        ops.push(dec);
        ops.extend_from_slice(extra);
        Self::emit_raw(&mut self.annot, OP_MEMBER_DECORATE, None, None, &ops);
    }

    pub fn exec_mode(&mut self, func: u32, mode: u32, extra: &[u32]) {
        let mut ops = Vec::with_capacity(2 + extra.len());
        ops.push(func);
        ops.push(mode);
        ops.extend_from_slice(extra);
        Self::emit_raw(&mut self.exec_modes, OP_EXECUTION_MODE, None, None, &ops);
    }

    pub fn exec_mode_id(&mut self, func: u32, mode: u32, extra: &[u32]) {
        let mut ops = Vec::with_capacity(2 + extra.len());
        ops.push(func);
        ops.push(mode);
        ops.extend_from_slice(extra);
        Self::emit_raw(&mut self.exec_modes, OP_EXECUTION_MODE_ID, None, None, &ops);
    }

    pub fn spec_const_u32(&mut self, spec_id: u32, default_val: u32) -> u32 {
        let u32t = self.ty_int(32, 0);
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_SPEC_CONSTANT, Some(u32t), Some(id), &[default_val]);
        self.decorate(id, DEC_SPEC_ID, &[spec_id]);
        id
    }

    /// Emit `LocalSizeId` using specialization constants SpecId 0, 1, 2 (defaulting to `default`).
    pub fn local_size_spec(&mut self, func: u32, default: [u32; 3]) {
        let sx = self.spec_const_u32(0, default[0].max(1));
        let sy = self.spec_const_u32(1, default[1].max(1));
        let sz = self.spec_const_u32(2, default[2].max(1));
        self.exec_mode_id(func, EM_LOCAL_SIZE_ID, &[sx, sy, sz]);
    }

    pub fn add_interface(&mut self, var: u32) {
        if !self.interface_vars.contains(&var) {
            self.interface_vars.push(var);
        }
    }

    pub fn entry_point(&mut self, model: u32, func: u32, name: &str) {
        let mut ops = vec![model, func];
        ops.extend(str_words(name));
        ops.extend_from_slice(&self.interface_vars);
        let mut w = Vec::new();
        Self::emit_raw(&mut w, OP_ENTRY_POINT, None, None, &ops);
        self.entry_points.push(w);
    }

    // ---- Types ----

    pub fn ty_void(&mut self) -> u32 {
        if let Some(&id) = self.ty_cache.get(&TyKey::Void) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_VOID, None, Some(id), &[]);
        self.ty_cache.insert(TyKey::Void, id);
        id
    }

    pub fn ty_bool(&mut self) -> u32 {
        if let Some(&id) = self.ty_cache.get(&TyKey::Bool) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_BOOL, None, Some(id), &[]);
        self.ty_cache.insert(TyKey::Bool, id);
        id
    }

    pub fn ty_int(&mut self, width: u32, signed: u32) -> u32 {
        match width {
            8 => {
                self.cap(CAP_INT8);
                self.cap(CAP_STORAGE_BUFFER_8BIT_ACCESS);
            }
            16 => {
                self.cap(CAP_INT16);
                self.cap(CAP_STORAGE_BUFFER_16BIT_ACCESS);
            }
            64 => self.cap(CAP_INT64),
            _ => {}
        }
        let key = TyKey::Int(width, signed);
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_INT, None, Some(id), &[width, signed]);
        self.ty_cache.insert(key, id);
        id
    }

    pub fn ty_float(&mut self, width: u32) -> u32 {
        match width {
            16 => {
                self.cap(CAP_FLOAT16);
                self.cap(CAP_STORAGE_BUFFER_16BIT_ACCESS);
            }
            64 => self.cap(CAP_FLOAT64),
            _ => {}
        }
        let key = TyKey::Float(width);
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_FLOAT, None, Some(id), &[width]);
        self.ty_cache.insert(key, id);
        id
    }

    pub fn ty_vec(&mut self, elem: u32, count: u32) -> u32 {
        let key = TyKey::Vec(elem, count);
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_VECTOR, None, Some(id), &[elem, count]);
        self.ty_cache.insert(key, id);
        id
    }

    pub fn ty_mat(&mut self, col_vec: u32, cols: u32) -> u32 {
        self.cap(CAP_MATRIX);
        let key = TyKey::Mat(col_vec, cols);
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_MATRIX, None, Some(id), &[col_vec, cols]);
        self.ty_cache.insert(key, id);
        id
    }

    pub fn ty_array(&mut self, elem: u32, len: u32, stride: Option<u32>) -> u32 {
        let len_c = self.const_u32(len.max(1));
        let key = TyKey::Array(elem, len.max(1), stride);
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_ARRAY, None, Some(id), &[elem, len_c]);
        if let Some(s) = stride {
            self.decorate(id, DEC_ARRAY_STRIDE, &[s]);
        }
        self.ty_cache.insert(key, id);
        id
    }

    pub fn ty_runtime_array(&mut self, elem: u32, stride: Option<u32>) -> u32 {
        let key = TyKey::RuntimeArray(elem, stride);
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_RUNTIME_ARRAY, None, Some(id), &[elem]);
        if let Some(s) = stride {
            self.decorate(id, DEC_ARRAY_STRIDE, &[s]);
        }
        self.ty_cache.insert(key, id);
        id
    }

    /// Structs are not deduplicated across layout differences so decorations stay clean.
    pub fn ty_struct(&mut self, members: &[u32]) -> u32 {
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_STRUCT, None, Some(id), members);
        id
    }

    /// Nominal struct type deduplicated by MSL struct name so every declaration,
    /// load, store, and composite construction shares the exact same SPIR-V type ID.
    pub fn ty_named_struct(&mut self, name: &str, members: &[u32]) -> u32 {
        if let Some(&id) = self.named_structs.get(name) {
            return id;
        }
        let id = self.ty_struct(members);
        self.named_structs.insert(name.to_string(), id);
        id
    }

    pub fn ty_ptr(&mut self, storage: u32, pointee: u32) -> u32 {
        let key = TyKey::Ptr(storage, pointee);
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_POINTER, None, Some(id), &[storage, pointee]);
        self.ty_cache.insert(key, id);
        id
    }

    pub fn ty_fn(&mut self, ret: u32, params: &[u32]) -> u32 {
        let key = TyKey::Fn(ret, params.to_vec());
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        let mut ops = Vec::with_capacity(1 + params.len());
        ops.push(ret);
        ops.extend_from_slice(params);
        Self::emit_raw(&mut self.types, OP_TYPE_FUNCTION, None, Some(id), &ops);
        self.ty_cache.insert(key, id);
        id
    }

    pub fn ty_image(&mut self, sampled_ty: u32, dim: u32, depth: u32, arrayed: u32, ms: u32, sampled: u32, format: u32) -> u32 {
        if dim == DIM_BUFFER {
            self.cap(CAP_IMAGE_BUFFER);
        }
        if sampled == 2 && format == 0 {
            self.cap(CAP_STORAGE_IMAGE_READ_WITHOUT_FORMAT);
            self.cap(CAP_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT);
        }
        let key = TyKey::Image(sampled_ty, dim, depth, arrayed, ms, sampled, format);
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_IMAGE, None, Some(id), &[sampled_ty, dim, depth, arrayed, ms, sampled, format]);
        self.ty_cache.insert(key, id);
        id
    }

    pub fn ty_sampler(&mut self) -> u32 {
        if let Some(&id) = self.ty_cache.get(&TyKey::Sampler) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_SAMPLER, None, Some(id), &[]);
        self.ty_cache.insert(TyKey::Sampler, id);
        id
    }

    pub fn ty_sampled_image(&mut self, img_ty: u32) -> u32 {
        let key = TyKey::SampledImage(img_ty);
        if let Some(&id) = self.ty_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_TYPE_SAMPLED_IMAGE, None, Some(id), &[img_ty]);
        self.ty_cache.insert(key, id);
        id
    }

    // ---- Constants ----

    pub fn const_bool(&mut self, v: bool) -> u32 {
        let key = ConstKey::Bool(v);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let bty = self.ty_bool();
        let id = self.id();
        Self::emit_raw(&mut self.types, if v { OP_CONSTANT_TRUE } else { OP_CONSTANT_FALSE }, Some(bty), Some(id), &[]);
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_scalar(&mut self, ty: u32, words: &[u32]) -> u32 {
        let key = ConstKey::Scalar(ty, words.to_vec());
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_CONSTANT, Some(ty), Some(id), words);
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_u32(&mut self, v: u32) -> u32 {
        let t = self.ty_int(32, 0);
        self.const_scalar(t, &[v])
    }

    pub fn const_i32(&mut self, v: i32) -> u32 {
        let t = self.ty_int(32, 1);
        self.const_scalar(t, &[v as u32])
    }

    pub fn const_u64(&mut self, v: u64) -> u32 {
        let t = self.ty_int(64, 0);
        self.const_scalar(t, &[v as u32, (v >> 32) as u32])
    }

    pub fn const_i64(&mut self, v: i64) -> u32 {
        let t = self.ty_int(64, 1);
        let u = v as u64;
        self.const_scalar(t, &[u as u32, (u >> 32) as u32])
    }

    pub fn const_f32(&mut self, v: f32) -> u32 {
        let t = self.ty_float(32);
        self.const_scalar(t, &[v.to_bits()])
    }

    pub fn const_f64(&mut self, v: f64) -> u32 {
        let t = self.ty_float(64);
        let u = v.to_bits();
        self.const_scalar(t, &[u as u32, (u >> 32) as u32])
    }

    pub fn const_f16(&mut self, bits: u16) -> u32 {
        let t = self.ty_float(16);
        self.const_scalar(t, &[bits as u32])
    }

    pub fn const_comp(&mut self, ty: u32, elems: &[u32]) -> u32 {
        let key = ConstKey::Comp(ty, elems.to_vec());
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_CONSTANT_COMPOSITE, Some(ty), Some(id), elems);
        self.const_cache.insert(key, id);
        id
    }

    pub fn const_null(&mut self, ty: u32) -> u32 {
        let key = ConstKey::Null(ty);
        if let Some(&id) = self.const_cache.get(&key) {
            return id;
        }
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_CONSTANT_NULL, Some(ty), Some(id), &[]);
        self.const_cache.insert(key, id);
        id
    }

    pub fn undef(&mut self, ty: u32) -> u32 {
        let id = self.id();
        Self::emit_raw(&mut self.types, OP_UNDEF, Some(ty), Some(id), &[]);
        id
    }

    // ---- Globals ----

    pub fn global(&mut self, ptr_ty: u32, storage: u32) -> u32 {
        let id = self.id();
        Self::emit_raw(&mut self.globals, OP_VARIABLE, Some(ptr_ty), Some(id), &[storage]);
        if self.version >= 0x0001_0400 || storage == SC_INPUT || storage == SC_OUTPUT {
            self.add_interface(id);
        }
        id
    }

    pub fn global_init(&mut self, ptr_ty: u32, storage: u32, init: u32) -> u32 {
        let id = self.id();
        Self::emit_raw(&mut self.globals, OP_VARIABLE, Some(ptr_ty), Some(id), &[storage, init]);
        if self.version >= 0x0001_0400 || storage == SC_INPUT || storage == SC_OUTPUT {
            self.add_interface(id);
        }
        id
    }

    // ---- Functions & instructions ----

    pub fn begin_fn(&mut self, fn_id: u32, ret_ty: u32, fn_ty: u32, param_tys: &[u32]) -> Vec<u32> {
        assert!(!self.in_fn, "nested begin_fn");
        self.in_fn = true;
        self.cur_fn_header.clear();
        self.cur_fn_entry_label = None;
        self.cur_fn_vars.clear();
        self.cur_fn_body.clear();
        self.block_terminated = false;
        Self::emit_raw(&mut self.cur_fn_header, OP_FUNCTION, Some(ret_ty), Some(fn_id), &[0, fn_ty]);
        let mut pids = Vec::with_capacity(param_tys.len());
        for &pt in param_tys {
            let pid = self.id();
            Self::emit_raw(&mut self.cur_fn_header, OP_FUNCTION_PARAMETER, Some(pt), Some(pid), &[]);
            pids.push(pid);
        }
        pids
    }

    pub fn label(&mut self, id: u32) {
        if self.cur_fn_entry_label.is_none() {
            self.cur_fn_entry_label = Some(id);
        } else {
            Self::emit_raw(&mut self.cur_fn_body, OP_LABEL, None, Some(id), &[]);
        }
        self.block_terminated = false;
    }

    /// Hoists a `Function`-storage variable into the function's entry block.
    pub fn fn_var(&mut self, elem_ty: u32) -> u32 {
        let pty = self.ty_ptr(SC_FUNCTION, elem_ty);
        let id = self.id();
        Self::emit_raw(&mut self.cur_fn_vars, OP_VARIABLE, Some(pty), Some(id), &[SC_FUNCTION]);
        id
    }

    pub fn inst(&mut self, op: u32, rty: u32, ops: &[u32]) -> u32 {
        let id = self.id();
        Self::emit_raw(&mut self.cur_fn_body, op, Some(rty), Some(id), ops);
        id
    }

    pub fn inst_void(&mut self, op: u32, ops: &[u32]) {
        Self::emit_raw(&mut self.cur_fn_body, op, None, None, ops);
        if matches!(op, OP_BRANCH | OP_BRANCH_CONDITIONAL | OP_SWITCH | OP_RETURN | OP_RETURN_VALUE | OP_KILL | OP_UNREACHABLE) {
            self.block_terminated = true;
        }
    }

    pub fn ext_inst(&mut self, rty: u32, glsl_op: u32, args: &[u32]) -> u32 {
        let ext = self.glsl();
        let mut ops = Vec::with_capacity(2 + args.len());
        ops.push(ext);
        ops.push(glsl_op);
        ops.extend_from_slice(args);
        self.inst(OP_EXT_INST, rty, &ops)
    }

    pub fn end_fn(&mut self) {
        assert!(self.in_fn);
        self.funcs.extend_from_slice(&self.cur_fn_header);
        if let Some(el) = self.cur_fn_entry_label {
            Self::emit_raw(&mut self.funcs, OP_LABEL, None, Some(el), &[]);
        }
        self.funcs.extend_from_slice(&self.cur_fn_vars);
        self.funcs.extend_from_slice(&self.cur_fn_body);
        Self::emit_raw(&mut self.funcs, OP_FUNCTION_END, None, None, &[]);
        self.in_fn = false;
    }

    // ---- Unified Metal-on-Vulkan ABI helpers ----

    /// Ensure the 64-byte `PushData` global exists and return `(var_id, struct_ty)`.
    pub fn push_data_var(&mut self) -> (u32, u32) {
        if let Some(p) = self.push_var {
            return p;
        }
        let u64t = self.ty_int(64, 0);
        let u32t = self.ty_int(32, 0);
        // [stage0_args: u64, stage1_args: u64, grid_x, grid_y, grid_z, local_x, local_y, local_z, rt_height, flags, tg_mem_bda: u64, reserved: u64]
        let st = self.ty_struct(&[u64t, u64t, u32t, u32t, u32t, u32t, u32t, u32t, u32t, u32t, u64t, u64t]);
        self.decorate(st, DEC_BLOCK, &[]);
        let offsets = [0u32, 8, 16, 20, 24, 28, 32, 36, 40, 44, 48, 56];
        for (i, &off) in offsets.iter().enumerate() {
            self.member_decorate(st, i as u32, DEC_OFFSET, &[off]);
        }
        let pty = self.ty_ptr(SC_PUSH_CONSTANT, st);
        let var = self.global(pty, SC_PUSH_CONSTANT);
        self.push_var = Some((var, st));
        (var, st)
    }

    /// Load a `u64` field from `PushData` (0 = stage0_args, 1 = stage1_args, 10 = tg_mem_bda).
    pub fn load_push_u64(&mut self, field: u32) -> u32 {
        let (pc, _) = self.push_data_var();
        let u64t = self.ty_int(64, 0);
        let pty = self.ty_ptr(SC_PUSH_CONSTANT, u64t);
        let idx = self.const_u32(field);
        let ptr = self.inst(OP_ACCESS_CHAIN, pty, &[pc, idx]);
        self.inst(OP_LOAD, u64t, &[ptr])
    }

    /// Load a `u32` field from `PushData` (2..=9).
    pub fn load_push_u32(&mut self, field: u32) -> u32 {
        let (pc, _) = self.push_data_var();
        let u32t = self.ty_int(32, 0);
        let pty = self.ty_ptr(SC_PUSH_CONSTANT, u32t);
        let idx = self.const_u32(field);
        let ptr = self.inst(OP_ACCESS_CHAIN, pty, &[pc, idx]);
        self.inst(OP_LOAD, u32t, &[ptr])
    }

    /// Load a `u64` value from `PhysicalStorageBuffer` address `bda`.
    pub fn load_bda_u64(&mut self, bda: u32) -> u32 {
        let u64t = self.ty_int(64, 0);
        let pty = self.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u64t);
        let ptr = self.inst(OP_CONVERT_U_TO_PTR, pty, &[bda]);
        self.inst(OP_LOAD, u64t, &[ptr, 0x2, 8])
    }

    /// Load a `u32` value from `PhysicalStorageBuffer` address `bda`.
    pub fn load_bda_u32(&mut self, bda: u32) -> u32 {
        let u32t = self.ty_int(32, 0);
        let pty = self.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u32t);
        let ptr = self.inst(OP_CONVERT_U_TO_PTR, pty, &[bda]);
        self.inst(OP_LOAD, u32t, &[ptr, 0x2, 4])
    }

    /// Load the GPU BDA (`u64`) of `[[buffer(buf_idx)]]` for `stage_slot` (0=vertex/compute, 1=fragment).
    pub fn load_stage_buffer_bda(&mut self, stage_slot: u32, buf_idx: u32) -> u32 {
        let table = self.load_push_u64(stage_slot);
        let off = self.const_u64((ARG_TABLE_BUFS_OFF + buf_idx * 8) as u64);
        let u64t = self.ty_int(64, 0);
        let addr = self.inst(OP_IADD, u64t, &[table, off]);
        self.load_bda_u64(addr)
    }

    /// Load the bindless heap slot (`u32`) of `[[texture(tex_idx)]]` for `stage_slot`.
    pub fn load_stage_texture_slot(&mut self, stage_slot: u32, tex_idx: u32) -> u32 {
        let table = self.load_push_u64(stage_slot);
        let off = self.const_u64((ARG_TABLE_TEXS_OFF + tex_idx * 4) as u64);
        let u64t = self.ty_int(64, 0);
        let addr = self.inst(OP_IADD, u64t, &[table, off]);
        self.load_bda_u32(addr)
    }

    /// Load the bindless heap slot (`u32`) of `[[sampler(samp_idx)]]` for `stage_slot`.
    pub fn load_stage_sampler_slot(&mut self, stage_slot: u32, samp_idx: u32) -> u32 {
        let table = self.load_push_u64(stage_slot);
        let off = self.const_u64((ARG_TABLE_SAMPS_OFF + samp_idx * 4) as u64);
        let u64t = self.ty_int(64, 0);
        let addr = self.inst(OP_IADD, u64t, &[table, off]);
        self.load_bda_u32(addr)
    }

    /// Get (or declare) the bindless descriptor array variable in Set 0 for `binding` and `elem_ty`.
    pub fn bindless_array(&mut self, binding: u32, elem_ty: u32) -> (u32, u32) {
        if let Some(&v) = self.bindless_vars.get(&(binding, elem_ty)) {
            return v;
        }
        self.cap(CAP_RUNTIME_DESCRIPTOR_ARRAY);
        self.cap(CAP_SHADER_NON_UNIFORM);
        match binding {
            B_SAMPLED | B_UTEXEL => self.cap(CAP_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING),
            B_STORAGE | B_STEXEL => self.cap(CAP_STORAGE_IMAGE_ARRAY_NON_UNIFORM_INDEXING),
            B_SAMPLER => self.cap(CAP_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING),
            _ => {}
        }
        let rarr = self.ty_runtime_array(elem_ty, None);
        let p_arr = self.ty_ptr(SC_UNIFORM_CONSTANT, rarr);
        let p_elem = self.ty_ptr(SC_UNIFORM_CONSTANT, elem_ty);
        let var = self.global(p_arr, SC_UNIFORM_CONSTANT);
        self.decorate(var, DEC_DESCRIPTOR_SET, &[0]);
        self.decorate(var, DEC_BINDING, &[binding]);
        self.bindless_vars.insert((binding, elem_ty), (var, p_elem));
        (var, p_elem)
    }

    /// Load an `OpTypeImage` or `OpTypeSampler` object from the bindless heap at `slot_u32`.
    pub fn load_bindless(&mut self, binding: u32, elem_ty: u32, slot_u32: u32) -> u32 {
        let (var, p_elem) = self.bindless_array(binding, elem_ty);
        let ptr = self.inst(OP_ACCESS_CHAIN, p_elem, &[var, slot_u32]);
        self.decorate(ptr, DEC_NON_UNIFORM, &[]);
        self.inst(OP_LOAD, elem_ty, &[ptr])
    }

    /// Emit final SPIR-V binary word stream.
    pub fn finish(self) -> Vec<u32> {
        let mut out = vec![0x0723_0203, self.version, 0, self.next_id, 0];
        for &c in &self.caps {
            Self::emit_raw(&mut out, OP_CAPABILITY, None, None, &[c]);
        }
        for e in &self.exts {
            let words = str_words(e);
            Self::emit_raw(&mut out, OP_EXTENSION, None, None, &words);
        }
        if let Some(ext_id) = self.glsl_ext {
            let words = str_words("GLSL.std.450");
            Self::emit_raw(&mut out, OP_EXT_INST_IMPORT, None, Some(ext_id), &words);
        }
        let addr_model = if self.physical_storage { 5348 } else { 0 };
        Self::emit_raw(&mut out, OP_MEMORY_MODEL, None, None, &[addr_model, 1]);
        for ep in &self.entry_points {
            out.extend_from_slice(ep);
        }
        out.extend_from_slice(&self.exec_modes);
        out.extend_from_slice(&self.annot);
        out.extend_from_slice(&self.types);
        out.extend_from_slice(&self.globals);
        out.extend_from_slice(&self.funcs);
        out
    }
}

pub fn str_words(s: &str) -> Vec<u32> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    while b.len() % 4 != 0 {
        b.push(0);
    }
    b.chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// Convert IEEE 754 `f32` to `f16` bit pattern (round-to-nearest-even).
pub fn f32_to_f16_bits(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32;
    let mant = b & 0x7fffff;
    if exp == 255 {
        return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = (mant | 0x800000) >> (14 - e);
        return sign | m as u16;
    }
    sign | ((e as u16) << 10) | ((mant >> 13) as u16)
}
