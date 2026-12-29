//! Clean, zero-dependency SPIR-V 1.3 binary emitter for Vulkan 1.3 shaders.

#![allow(dead_code)]

use std::collections::HashMap;

pub const SPIRV_MAGIC: u32 = 0x0723_0203;
pub const SPIRV_VERSION_1_3: u32 = 0x0001_0300;
pub const OBUNTU_GENERATOR: u32 = 0x4f42_4e54;

// Execution Models
pub const EXEC_MODEL_VERTEX: u32 = 0;
pub const EXEC_MODEL_FRAGMENT: u32 = 4;
pub const EXEC_MODEL_GLCOMPUTE: u32 = 5;

// Execution Modes
pub const EXEC_MODE_ORIGIN_UPPER_LEFT: u32 = 7;
pub const EXEC_MODE_LOCAL_SIZE: u32 = 17;

// Storage Classes
pub const SC_UNIFORM_CONSTANT: u32 = 0;
pub const SC_INPUT: u32 = 1;
pub const SC_UNIFORM: u32 = 2;
pub const SC_OUTPUT: u32 = 3;
pub const SC_PRIVATE: u32 = 6;
pub const SC_FUNCTION: u32 = 7;
pub const SC_STORAGE_BUFFER: u32 = 12;

// Decorations
pub const DEC_BLOCK: u32 = 2;
pub const DEC_COL_MAJOR: u32 = 5;
pub const DEC_ARRAY_STRIDE: u32 = 6;
pub const DEC_MATRIX_STRIDE: u32 = 7;
pub const DEC_SPEC_ID: u32 = 1;
pub const DEC_BUILTIN: u32 = 11;
pub const DEC_FLAT: u32 = 14;
pub const DEC_LOCATION: u32 = 30;
pub const DEC_BINDING: u32 = 33;
pub const DEC_DESCRIPTOR_SET: u32 = 34;
pub const DEC_OFFSET: u32 = 35;

// BuiltIns
pub const BUILTIN_POSITION: u32 = 0;
pub const BUILTIN_POINT_SIZE: u32 = 1;
pub const BUILTIN_FRAG_COORD: u32 = 15;
pub const BUILTIN_POINT_COORD: u32 = 16;
pub const BUILTIN_FRONT_FACING: u32 = 17;
pub const BUILTIN_NUM_WORKGROUPS: u32 = 24;
pub const BUILTIN_WORKGROUP_SIZE: u32 = 25;
pub const BUILTIN_WORKGROUP_ID: u32 = 26;
pub const BUILTIN_LOCAL_INVOCATION_ID: u32 = 27;
pub const BUILTIN_GLOBAL_INVOCATION_ID: u32 = 28;
pub const BUILTIN_LOCAL_INVOCATION_INDEX: u32 = 29;
pub const BUILTIN_VERTEX_INDEX: u32 = 42;
pub const BUILTIN_INSTANCE_INDEX: u32 = 43;
/// `SPV_KHR_fragment_shader_barycentric`.
pub const BUILTIN_BARY_COORD: u32 = 5286;
pub const BUILTIN_BARY_COORD_NO_PERSP: u32 = 5287;
pub const CAP_FRAGMENT_BARYCENTRIC: u32 = 5284;
pub const CAP_FLOAT16: u32 = 9;
pub const CAP_INT64: u32 = 11;
pub const CAP_INT16: u32 = 22;
pub const CAP_INT8: u32 = 39;
pub const CAP_STORAGE_BUFFER_16BIT_ACCESS: u32 = 4433;
pub const CAP_STORAGE_BUFFER_8BIT_ACCESS: u32 = 4448;

// SPIR-V Opcodes
pub const OP_NAME: u16 = 5;
pub const OP_EXT_INST_IMPORT: u16 = 11;
pub const OP_EXT_INST: u16 = 12;
pub const OP_MEMORY_MODEL: u16 = 14;
pub const OP_ENTRY_POINT: u16 = 15;
pub const OP_EXECUTION_MODE: u16 = 16;
pub const OP_EXTENSION: u16 = 10;
pub const OP_CAPABILITY: u16 = 17;
pub const OP_TYPE_VOID: u16 = 19;
pub const OP_TYPE_BOOL: u16 = 20;
pub const OP_TYPE_INT: u16 = 21;
pub const OP_TYPE_FLOAT: u16 = 22;
pub const OP_TYPE_VECTOR: u16 = 23;
pub const OP_TYPE_MATRIX: u16 = 24;
pub const OP_TYPE_IMAGE: u16 = 25;
pub const OP_TYPE_SAMPLER: u16 = 26;
pub const OP_TYPE_SAMPLED_IMAGE: u16 = 27;
pub const OP_TYPE_ARRAY: u16 = 28;
pub const OP_TYPE_RUNTIME_ARRAY: u16 = 29;
pub const OP_TYPE_STRUCT: u16 = 30;
pub const OP_TYPE_POINTER: u16 = 32;
pub const OP_TYPE_FUNCTION: u16 = 33;
pub const OP_CONSTANT_TRUE: u16 = 41;
pub const OP_CONSTANT_FALSE: u16 = 42;
pub const OP_CONSTANT: u16 = 43;
pub const OP_CONSTANT_COMPOSITE: u16 = 44;
pub const OP_SPEC_CONSTANT: u16 = 50;
pub const OP_SPEC_CONSTANT_COMPOSITE: u16 = 51;
pub const OP_FUNCTION: u16 = 54;
pub const OP_FUNCTION_END: u16 = 56;
pub const OP_VARIABLE: u16 = 59;
pub const OP_LOAD: u16 = 61;
pub const OP_STORE: u16 = 62;
pub const OP_ACCESS_CHAIN: u16 = 65;
pub const OP_DECORATE: u16 = 71;
pub const OP_MEMBER_DECORATE: u16 = 72;
pub const OP_VECTOR_SHUFFLE: u16 = 79;
pub const OP_COMPOSITE_CONSTRUCT: u16 = 80;
pub const OP_COMPOSITE_EXTRACT: u16 = 81;
pub const OP_COMPOSITE_INSERT: u16 = 82;
pub const OP_TRANSPOSE: u16 = 84;
pub const OP_SAMPLED_IMAGE: u16 = 86;
pub const OP_IMAGE_SAMPLE_IMPLICIT_LOD: u16 = 87;
pub const OP_IMAGE_SAMPLE_EXPLICIT_LOD: u16 = 88;
pub const OP_IMAGE_FETCH: u16 = 95;
pub const OP_IMAGE_GATHER: u16 = 96;
pub const OP_IMAGE_READ: u16 = 98;
pub const OP_IMAGE_WRITE: u16 = 99;
pub const OP_IMAGE_QUERY_SIZE_LOD: u16 = 103;
pub const OP_IMAGE_QUERY_SIZE: u16 = 104;
pub const OP_CONVERT_F_TO_U: u16 = 109;
pub const OP_CONVERT_F_TO_S: u16 = 110;
pub const OP_CONVERT_S_TO_F: u16 = 111;
pub const OP_CONVERT_U_TO_F: u16 = 112;
pub const OP_BITCAST: u16 = 124;
pub const OP_SNEGATE: u16 = 126;
pub const OP_FNEGATE: u16 = 127;
pub const OP_IADD: u16 = 128;
pub const OP_FADD: u16 = 129;
pub const OP_ISUB: u16 = 130;
pub const OP_FSUB: u16 = 131;
pub const OP_U_CONVERT: u16 = 113;
pub const OP_S_CONVERT: u16 = 114;
pub const OP_F_CONVERT: u16 = 115;
pub const OP_IMUL: u16 = 132;
pub const OP_FMUL: u16 = 133;
pub const OP_UDIV: u16 = 134;
pub const OP_SDIV: u16 = 135;
pub const OP_FDIV: u16 = 136;
pub const OP_UMOD: u16 = 137;
pub const OP_SREM: u16 = 138;
pub const OP_FREM: u16 = 140;
pub const OP_VECTOR_TIMES_SCALAR: u16 = 142;
pub const OP_MATRIX_TIMES_SCALAR: u16 = 143;
pub const OP_MATRIX_TIMES_VECTOR: u16 = 145;
pub const OP_VECTOR_TIMES_MATRIX: u16 = 144;
pub const OP_MATRIX_TIMES_MATRIX: u16 = 146;
pub const OP_DOT: u16 = 148;
pub const OP_ANY: u16 = 154;
pub const OP_ALL: u16 = 155;
pub const OP_IS_NAN: u16 = 156;
pub const OP_IS_INF: u16 = 157;
pub const OP_LOGICAL_EQUAL: u16 = 164;
pub const OP_LOGICAL_NOT_EQUAL: u16 = 165;
pub const OP_LOGICAL_OR: u16 = 166;
pub const OP_LOGICAL_AND: u16 = 167;
pub const OP_LOGICAL_NOT: u16 = 168;
pub const OP_SELECT: u16 = 169;
pub const OP_IEQUAL: u16 = 170;
pub const OP_INOT_EQUAL: u16 = 171;
pub const OP_UGREATER_THAN: u16 = 172;
pub const OP_SGREATER_THAN: u16 = 173;
pub const OP_UGREATER_THAN_EQUAL: u16 = 174;
pub const OP_SGREATER_THAN_EQUAL: u16 = 175;
pub const OP_ULESS_THAN: u16 = 176;
pub const OP_SLESS_THAN: u16 = 177;
pub const OP_ULESS_THAN_EQUAL: u16 = 178;
pub const OP_SLESS_THAN_EQUAL: u16 = 179;
pub const OP_FORD_EQUAL: u16 = 180;
pub const OP_FUNORD_NOT_EQUAL: u16 = 183;
pub const OP_FORD_LESS_THAN: u16 = 184;
pub const OP_FORD_GREATER_THAN: u16 = 186;
pub const OP_FORD_LESS_THAN_EQUAL: u16 = 188;
pub const OP_FORD_GREATER_THAN_EQUAL: u16 = 190;
pub const OP_SHIFT_RIGHT_LOGICAL: u16 = 194;
pub const OP_SHIFT_RIGHT_ARITHMETIC: u16 = 195;
pub const OP_SHIFT_LEFT_LOGICAL: u16 = 196;
pub const OP_BITWISE_OR: u16 = 197;
pub const OP_BITWISE_XOR: u16 = 198;
pub const OP_BITWISE_AND: u16 = 199;
pub const OP_NOT: u16 = 200;
pub const OP_BIT_REVERSE: u16 = 204;
pub const OP_BIT_COUNT: u16 = 205;
pub const OP_DPDX: u16 = 207;
pub const OP_DPDY: u16 = 208;
pub const OP_FWIDTH: u16 = 209;
pub const OP_ATOMIC_EXCHANGE: u16 = 229;
pub const OP_ATOMIC_IADD: u16 = 234;
pub const OP_ATOMIC_SMIN: u16 = 236;
pub const OP_ATOMIC_UMIN: u16 = 237;
pub const OP_ATOMIC_SMAX: u16 = 238;
pub const OP_ATOMIC_UMAX: u16 = 239;
pub const OP_ATOMIC_AND: u16 = 240;
pub const OP_ATOMIC_OR: u16 = 241;
pub const OP_ATOMIC_XOR: u16 = 242;
pub const OP_SELECTION_MERGE: u16 = 247;
pub const OP_SWITCH: u16 = 251;
pub const OP_LOOP_MERGE: u16 = 246;
pub const OP_LABEL: u16 = 248;
pub const OP_BRANCH: u16 = 249;
pub const OP_BRANCH_CONDITIONAL: u16 = 250;
pub const OP_KILL: u16 = 252;
pub const OP_RETURN: u16 = 253;

// GLSL.std.450 opcodes
pub const GLSL_ROUND: u32 = 1;
pub const GLSL_FABS: u32 = 4;
pub const GLSL_SABS: u32 = 5;
pub const GLSL_FSIGN: u32 = 6;
pub const GLSL_FLOOR: u32 = 8;
pub const GLSL_CEIL: u32 = 9;
pub const GLSL_FRACT: u32 = 10;
pub const GLSL_SIN: u32 = 13;
pub const GLSL_COS: u32 = 14;
pub const GLSL_TAN: u32 = 15;
pub const GLSL_ASIN: u32 = 16;
pub const GLSL_ACOS: u32 = 17;
pub const GLSL_ATAN: u32 = 18;
pub const GLSL_ATAN2: u32 = 25;
pub const GLSL_POW: u32 = 26;
pub const GLSL_EXP: u32 = 27;
pub const GLSL_LOG: u32 = 28;
pub const GLSL_EXP2: u32 = 29;
pub const GLSL_LOG2: u32 = 30;
pub const GLSL_SQRT: u32 = 31;
pub const GLSL_INVERSE_SQRT: u32 = 32;
pub const GLSL_DETERMINANT: u32 = 33;
pub const GLSL_MATRIX_INVERSE: u32 = 34;
pub const GLSL_TRUNC: u32 = 3;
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
pub const GLSL_PACK_SNORM_4X8: u32 = 54;
pub const GLSL_PACK_UNORM_4X8: u32 = 55;
pub const GLSL_PACK_SNORM_2X16: u32 = 56;
pub const GLSL_PACK_UNORM_2X16: u32 = 57;
pub const GLSL_PACK_HALF_2X16: u32 = 58;
pub const GLSL_UNPACK_SNORM_2X16: u32 = 61;
pub const GLSL_UNPACK_UNORM_2X16: u32 = 62;
pub const GLSL_UNPACK_SNORM_4X8: u32 = 63;
pub const GLSL_UNPACK_UNORM_4X8: u32 = 64;
pub const GLSL_UNPACK_HALF_2X16: u32 = 65;
pub const GLSL_LENGTH: u32 = 66;
pub const GLSL_DISTANCE: u32 = 67;
pub const GLSL_CROSS: u32 = 68;
pub const GLSL_NORMALIZE: u32 = 69;
pub const GLSL_REFLECT: u32 = 71;
pub const GLSL_REFRACT: u32 = 72;
pub const GLSL_FIND_I_LSB: u32 = 73;
pub const GLSL_FIND_S_MSB: u32 = 74;
pub const GLSL_FIND_U_MSB: u32 = 75;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum TypeKey {
    Void,
    Bool,
    Int(u32, u32),
    Float(u32),
    Vec(u32, u32),
    Mat(u32, u32),
    Image2D(u32, u32, u32), // sampled_ty, sampled_flag(1=sampled,2=storage), format
    Sampler,
    SampledImage(u32),
    Array(u32, u32, u32),   // elem_ty, len_const_id, stride (0: none)
    RuntimeArray(u32, u32), // elem_ty, stride
    Ptr(u32, u32),          // storage_class, pointee_ty
    Fn(u32, Vec<u32>),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum ConstKey {
    Bool(bool),
    Scalar32(u32, u32), // ty_id, raw bits
    Composite(u32, Vec<u32>),
}

pub struct SpirvBuilder {
    next_id: u32,
    pub glsl_ext: u32,
    capabilities: Vec<u32>,
    extensions: Vec<u32>,
    entry_points: Vec<u32>,
    exec_modes: Vec<u32>,
    debug: Vec<u32>,
    annotations: Vec<u32>,
    types_consts_globals: Vec<u32>,
    func_vars: Vec<u32>,
    func_body: Vec<u32>,
    type_cache: HashMap<TypeKey, u32>,
    const_cache: HashMap<ConstKey, u32>,
    has_image_query: bool,
}

impl SpirvBuilder {
    pub fn new() -> Self {
        let mut b = Self {
            next_id: 1,
            glsl_ext: 0,
            capabilities: Vec::new(),
            extensions: Vec::new(),
            entry_points: Vec::new(),
            exec_modes: Vec::new(),
            debug: Vec::new(),
            annotations: Vec::new(),
            types_consts_globals: Vec::new(),
            func_vars: Vec::new(),
            func_body: Vec::new(),
            type_cache: HashMap::new(),
            const_cache: HashMap::new(),
            has_image_query: false,
        };
        b.emit_cap(1); // Shader
        b.glsl_ext = b.alloc_id();
        b
    }

    pub fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn require_image_query(&mut self) {
        if !self.has_image_query {
            self.has_image_query = true;
            self.emit_cap(50); // ImageQuery
        }
    }

    pub fn emit_cap(&mut self, cap: u32) {
        let mut inst = Vec::new();
        push_inst(&mut inst, OP_CAPABILITY, &[cap]);
        if self.capabilities.chunks_exact(2).any(|c| c == inst) {
            return;
        }
        push_inst(&mut self.capabilities, OP_CAPABILITY, &[cap]);
    }

    /// Declares a SPIR-V extension (once).
    pub fn extension(&mut self, name: &str) {
        let mut ops = Vec::new();
        encode_str(&mut ops, name);
        let mut inst = Vec::new();
        push_inst(&mut inst, OP_EXTENSION, &ops);
        if !self.extensions.windows(inst.len()).any(|w| w == inst) {
            self.extensions.extend(inst);
        }
    }

    pub fn entry_point(&mut self, exec_model: u32, func_id: u32, name: &str, interface: &[u32]) {
        let mut ops = vec![exec_model, func_id];
        encode_str(&mut ops, name);
        ops.extend_from_slice(interface);
        push_inst(&mut self.entry_points, OP_ENTRY_POINT, &ops);
    }

    pub fn execution_mode(&mut self, func_id: u32, mode: u32, args: &[u32]) {
        let mut ops = vec![func_id, mode];
        ops.extend_from_slice(args);
        push_inst(&mut self.exec_modes, OP_EXECUTION_MODE, &ops);
    }

    pub fn name(&mut self, id: u32, name: &str) {
        let mut ops = vec![id];
        encode_str(&mut ops, name);
        push_inst(&mut self.debug, OP_NAME, &ops);
    }

    pub fn decorate(&mut self, target: u32, dec: u32, args: &[u32]) {
        let mut ops = vec![target, dec];
        ops.extend_from_slice(args);
        push_inst(&mut self.annotations, OP_DECORATE, &ops);
    }

    pub fn member_decorate(&mut self, struct_ty: u32, member: u32, dec: u32, args: &[u32]) {
        let mut ops = vec![struct_ty, member, dec];
        ops.extend_from_slice(args);
        push_inst(&mut self.annotations, OP_MEMBER_DECORATE, &ops);
    }

    // ---- Types ----

    pub fn ty_void(&mut self) -> u32 {
        if let Some(&id) = self.type_cache.get(&TypeKey::Void) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_VOID, &[id]);
        self.type_cache.insert(TypeKey::Void, id);
        id
    }

    pub fn ty_bool(&mut self) -> u32 {
        if let Some(&id) = self.type_cache.get(&TypeKey::Bool) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_BOOL, &[id]);
        self.type_cache.insert(TypeKey::Bool, id);
        id
    }

    pub fn ty_int(&mut self, width: u32, signed: bool) -> u32 {
        let s = u32::from(signed);
        let k = TypeKey::Int(width, s);
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        match width {
            8 => {
                self.emit_cap(CAP_INT8);
                self.emit_cap(CAP_STORAGE_BUFFER_8BIT_ACCESS);
                self.extension("SPV_KHR_8bit_storage");
            }
            16 => {
                self.emit_cap(CAP_INT16);
                self.emit_cap(CAP_STORAGE_BUFFER_16BIT_ACCESS);
            }
            64 => self.emit_cap(CAP_INT64),
            _ => {}
        }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_INT, &[id, width, s]);
        self.type_cache.insert(k, id);
        id
    }

    pub fn ty_float(&mut self, width: u32) -> u32 {
        let k = TypeKey::Float(width);
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        if width == 16 {
            self.emit_cap(CAP_FLOAT16);
            self.emit_cap(CAP_STORAGE_BUFFER_16BIT_ACCESS);
        }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_FLOAT, &[id, width]);
        self.type_cache.insert(k, id);
        id
    }

    pub fn ty_vec(&mut self, elem_ty: u32, count: u32) -> u32 {
        let k = TypeKey::Vec(elem_ty, count);
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_VECTOR, &[id, elem_ty, count]);
        self.type_cache.insert(k, id);
        id
    }

    pub fn ty_mat(&mut self, col_ty: u32, cols: u32) -> u32 {
        let k = TypeKey::Mat(col_ty, cols);
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_MATRIX, &[id, col_ty, cols]);
        self.type_cache.insert(k, id);
        id
    }

    pub fn ty_image_2d(&mut self, sampled_ty: u32, storage: bool) -> u32 {
        let sampled_flag = if storage { 2 } else { 1 };
        let fmt = if storage { 4 } else { 0 }; // 4 = Rgba8, 0 = Unknown
        let k = TypeKey::Image2D(sampled_ty, sampled_flag, fmt);
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        let id = self.alloc_id();
        // OpTypeImage %id %sampled_ty Dim2D(1) depth(0) arrayed(0) ms(0) sampled(1|2) format
        push_inst(&mut self.types_consts_globals, OP_TYPE_IMAGE, &[id, sampled_ty, 1, 0, 0, 0, sampled_flag, fmt]);
        self.type_cache.insert(k, id);
        id
    }

    pub fn ty_sampler(&mut self) -> u32 {
        if let Some(&id) = self.type_cache.get(&TypeKey::Sampler) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_SAMPLER, &[id]);
        self.type_cache.insert(TypeKey::Sampler, id);
        id
    }

    pub fn ty_sampled_image(&mut self, img_ty: u32) -> u32 {
        let k = TypeKey::SampledImage(img_ty);
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_SAMPLED_IMAGE, &[id, img_ty]);
        self.type_cache.insert(k, id);
        id
    }

    /// An array laid out `stride` bytes apart, or with no layout if it is 0.
    pub fn ty_array(&mut self, elem_ty: u32, len: u32, stride: u32) -> u32 {
        let len_id = self.const_u32(len);
        let k = TypeKey::Array(elem_ty, len_id, stride);
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_ARRAY, &[id, elem_ty, len_id]);
        if stride != 0 {
            self.decorate(id, DEC_ARRAY_STRIDE, &[stride]);
        }
        self.type_cache.insert(k, id);
        id
    }

    pub fn ty_runtime_array(&mut self, elem_ty: u32, stride: u32) -> u32 {
        let k = TypeKey::RuntimeArray(elem_ty, stride);
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_RUNTIME_ARRAY, &[id, elem_ty]);
        self.decorate(id, DEC_ARRAY_STRIDE, &[stride]);
        self.type_cache.insert(k, id);
        id
    }

    pub fn ty_struct(&mut self, members: &[u32]) -> u32 {
        let id = self.alloc_id();
        let mut ops = vec![id];
        ops.extend_from_slice(members);
        push_inst(&mut self.types_consts_globals, OP_TYPE_STRUCT, &ops);
        id
    }

    pub fn ty_ptr(&mut self, storage_class: u32, pointee: u32) -> u32 {
        let k = TypeKey::Ptr(storage_class, pointee);
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_TYPE_POINTER, &[id, storage_class, pointee]);
        self.type_cache.insert(k, id);
        id
    }

    pub fn ty_fn(&mut self, ret_ty: u32, params: &[u32]) -> u32 {
        let k = TypeKey::Fn(ret_ty, params.to_vec());
        if let Some(&id) = self.type_cache.get(&k) { return id; }
        let id = self.alloc_id();
        let mut ops = vec![id, ret_ty];
        ops.extend_from_slice(params);
        push_inst(&mut self.types_consts_globals, OP_TYPE_FUNCTION, &ops);
        self.type_cache.insert(k, id);
        id
    }

    // ---- Constants ----

    pub fn const_bool(&mut self, v: bool) -> u32 {
        let k = ConstKey::Bool(v);
        if let Some(&id) = self.const_cache.get(&k) { return id; }
        let ty = self.ty_bool();
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, if v { OP_CONSTANT_TRUE } else { OP_CONSTANT_FALSE }, &[ty, id]);
        self.const_cache.insert(k, id);
        id
    }

    pub fn const_u32(&mut self, v: u32) -> u32 {
        let ty = self.ty_int(32, false);
        let k = ConstKey::Scalar32(ty, v);
        if let Some(&id) = self.const_cache.get(&k) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_CONSTANT, &[ty, id, v]);
        self.const_cache.insert(k, id);
        id
    }

    /// A small constant of a numeric type of any width.
    pub fn const_width(&mut self, ty: u32, width: u32, v: u32) -> u32 {
        let k = ConstKey::Scalar32(ty, v);
        if let Some(&id) = self.const_cache.get(&k) { return id; }
        let id = self.alloc_id();
        let words = [ty, id, v, 0];
        push_inst(&mut self.types_consts_globals, OP_CONSTANT, &words[..if width == 64 { 4 } else { 3 }]);
        self.const_cache.insert(k, id);
        id
    }

    /// A `uvec3` whose components are specialization constants `first_id..first_id + 3`.
    pub fn spec_uvec3(&mut self, first_id: u32, default: u32) -> u32 {
        let ty = self.ty_int(32, false);
        let v3 = self.ty_vec(ty, 3);
        let parts: [u32; 3] = std::array::from_fn(|i| {
            let id = self.alloc_id();
            push_inst(&mut self.types_consts_globals, OP_SPEC_CONSTANT, &[ty, id, default]);
            self.decorate(id, DEC_SPEC_ID, &[first_id + i as u32]);
            id
        });
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_SPEC_CONSTANT_COMPOSITE, &[v3, id, parts[0], parts[1], parts[2]]);
        id
    }

    pub fn const_i32(&mut self, v: i32) -> u32 {
        let ty = self.ty_int(32, true);
        let k = ConstKey::Scalar32(ty, v as u32);
        if let Some(&id) = self.const_cache.get(&k) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_CONSTANT, &[ty, id, v as u32]);
        self.const_cache.insert(k, id);
        id
    }

    pub fn const_f32(&mut self, v: f32) -> u32 {
        let ty = self.ty_float(32);
        let bits = v.to_bits();
        let k = ConstKey::Scalar32(ty, bits);
        if let Some(&id) = self.const_cache.get(&k) { return id; }
        let id = self.alloc_id();
        push_inst(&mut self.types_consts_globals, OP_CONSTANT, &[ty, id, bits]);
        self.const_cache.insert(k, id);
        id
    }

    pub fn const_composite(&mut self, ty: u32, elems: &[u32]) -> u32 {
        let k = ConstKey::Composite(ty, elems.to_vec());
        if let Some(&id) = self.const_cache.get(&k) { return id; }
        let id = self.alloc_id();
        let mut ops = vec![ty, id];
        ops.extend_from_slice(elems);
        push_inst(&mut self.types_consts_globals, OP_CONSTANT_COMPOSITE, &ops);
        self.const_cache.insert(k, id);
        id
    }

    // ---- Globals & Local Vars ----

    pub fn global_var(&mut self, pointee_ty: u32, storage_class: u32, initializer: Option<u32>) -> u32 {
        let ptr_ty = self.ty_ptr(storage_class, pointee_ty);
        let id = self.alloc_id();
        if let Some(init) = initializer {
            push_inst(&mut self.types_consts_globals, OP_VARIABLE, &[ptr_ty, id, storage_class, init]);
        } else {
            push_inst(&mut self.types_consts_globals, OP_VARIABLE, &[ptr_ty, id, storage_class]);
        }
        id
    }

    pub fn local_var(&mut self, pointee_ty: u32) -> u32 {
        let ptr_ty = self.ty_ptr(SC_FUNCTION, pointee_ty);
        let id = self.alloc_id();
        push_inst(&mut self.func_vars, OP_VARIABLE, &[ptr_ty, id, SC_FUNCTION]);
        id
    }

    // ---- Function body instructions ----

    pub fn emit(&mut self, opcode: u16, operands: &[u32]) {
        push_inst(&mut self.func_body, opcode, operands);
    }

    pub fn emit_res(&mut self, opcode: u16, res_ty: u32, args: &[u32]) -> u32 {
        let id = self.alloc_id();
        let mut ops = Vec::with_capacity(2 + args.len());
        ops.push(res_ty);
        ops.push(id);
        ops.extend_from_slice(args);
        push_inst(&mut self.func_body, opcode, &ops);
        id
    }

    pub fn emit_glsl(&mut self, res_ty: u32, glsl_op: u32, args: &[u32]) -> u32 {
        let id = self.alloc_id();
        let mut ops = Vec::with_capacity(4 + args.len());
        ops.push(res_ty);
        ops.push(id);
        ops.push(self.glsl_ext);
        ops.push(glsl_op);
        ops.extend_from_slice(args);
        push_inst(&mut self.func_body, OP_EXT_INST, &ops);
        id
    }

    pub fn label(&mut self, id: u32) {
        push_inst(&mut self.func_body, OP_LABEL, &[id]);
    }

    /// Assemble the complete SPIR-V 1.3 binary word stream for a single entry-point function `main`.
    pub fn finish_single_entry(mut self, main_fn_id: u32) -> Vec<u32> {
        let void_ty = self.ty_void();
        let fn_ty = self.ty_fn(void_ty, &[]);
        let entry_lbl = self.alloc_id();

        let mut ext_import = Vec::new();
        let mut ext_ops = vec![self.glsl_ext];
        encode_str(&mut ext_ops, "GLSL.std.450");
        push_inst(&mut ext_import, OP_EXT_INST_IMPORT, &ext_ops);

        let mut mem_model = Vec::new();
        push_inst(&mut mem_model, OP_MEMORY_MODEL, &[0, 1]); // Logical, GLSL450

        let mut func = Vec::new();
        push_inst(&mut func, OP_FUNCTION, &[void_ty, main_fn_id, 0, fn_ty]);
        push_inst(&mut func, OP_LABEL, &[entry_lbl]);
        func.extend_from_slice(&self.func_vars);
        func.extend_from_slice(&self.func_body);
        push_inst(&mut func, OP_FUNCTION_END, &[]);

        let mut words = Vec::with_capacity(
            5 + self.capabilities.len()
                + ext_import.len()
                + mem_model.len()
                + self.entry_points.len()
                + self.exec_modes.len()
                + self.debug.len()
                + self.annotations.len()
                + self.types_consts_globals.len()
                + func.len(),
        );
        words.push(SPIRV_MAGIC);
        words.push(SPIRV_VERSION_1_3);
        words.push(OBUNTU_GENERATOR);
        words.push(self.next_id);
        words.push(0);
        words.extend_from_slice(&self.capabilities);
        words.extend_from_slice(&self.extensions);
        words.extend_from_slice(&ext_import);
        words.extend_from_slice(&mem_model);
        words.extend_from_slice(&self.entry_points);
        words.extend_from_slice(&self.exec_modes);
        words.extend_from_slice(&self.debug);
        words.extend_from_slice(&self.annotations);
        words.extend_from_slice(&self.types_consts_globals);
        words.extend_from_slice(&func);
        words
    }
}

fn push_inst(dst: &mut Vec<u32>, opcode: u16, operands: &[u32]) {
    let wc = (1 + operands.len()) as u32;
    dst.push((wc << 16) | (opcode as u32));
    dst.extend_from_slice(operands);
}

fn encode_str(dst: &mut Vec<u32>, s: &str) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let mut w = 0u32;
        for b in 0..4 {
            if i + b < bytes.len() {
                w |= (bytes[i + b] as u32) << (b * 8);
            }
        }
        dst.push(w);
        i += 4;
    }
    if bytes.len() % 4 == 0 {
        dst.push(0);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ValType {
    Void,
    Bool,
    Int(u32, u32),
    Float(u32),
    Vec(u32, u32),
    Mat(u32, u32),
    Array(u32),
    RuntimeArray(u32),
    Struct(Vec<u32>),
    Image,
    Sampler,
    SampledImage,
    Ptr(u32, u32), // storage_class, pointee_ty_id
    Fn,
}

/// Fast structural & type validator for SPIR-V 1.3 modules emitted by `msl_spirv`
/// so malformed modules are rejected cleanly in Rust before touching the GPU driver.
pub fn validate_spirv(words: &[u32]) -> Result<(), String> {
    if words.len() < 5 || words[0] != SPIRV_MAGIC {
        return Err("invalid SPIR-V header".into());
    }
    let bound = words[3];
    let mut types: HashMap<u32, ValType> = HashMap::new();
    let mut val_types: HashMap<u32, u32> = HashMap::new(); // result_id -> type_id
    let mut sets: HashMap<u32, u32> = HashMap::new();
    let mut bindings: HashMap<u32, u32> = HashMap::new();
    let mut builtins: HashMap<u32, u32> = HashMap::new();

    let mut pos = 5usize;
    let mut in_func = false;
    let mut after_term = false;

    while pos < words.len() {
        let header = words[pos];
        let wc = (header >> 16) as usize;
        let op = (header & 0xffff) as u16;
        if wc == 0 || pos + wc > words.len() {
            return Err(format!("truncated SPIR-V instruction op={op} at word {pos}"));
        }
        let ops = &words[pos + 1..pos + wc];
        pos += wc;

        match op {
            OP_DECORATE => {
                if ops.len() >= 3 {
                    match ops[1] {
                        DEC_DESCRIPTOR_SET => { sets.insert(ops[0], ops[2]); }
                        DEC_BINDING => { bindings.insert(ops[0], ops[2]); }
                        DEC_BUILTIN => { builtins.insert(ops[0], ops[2]); }
                        _ => {}
                    }
                }
            }
            OP_TYPE_VOID => { if let Some(&id) = ops.first() { types.insert(id, ValType::Void); } }
            OP_TYPE_BOOL => { if let Some(&id) = ops.first() { types.insert(id, ValType::Bool); } }
            OP_TYPE_INT => { if ops.len() >= 3 { types.insert(ops[0], ValType::Int(ops[1], ops[2])); } }
            OP_TYPE_FLOAT => { if ops.len() >= 2 { types.insert(ops[0], ValType::Float(ops[1])); } }
            OP_TYPE_VECTOR => { if ops.len() >= 3 { types.insert(ops[0], ValType::Vec(ops[1], ops[2])); } }
            OP_TYPE_MATRIX => { if ops.len() >= 3 { types.insert(ops[0], ValType::Mat(ops[1], ops[2])); } }
            OP_TYPE_ARRAY => { if ops.len() >= 2 { types.insert(ops[0], ValType::Array(ops[1])); } }
            OP_TYPE_RUNTIME_ARRAY => { if ops.len() >= 2 { types.insert(ops[0], ValType::RuntimeArray(ops[1])); } }
            OP_TYPE_STRUCT => { if !ops.is_empty() { types.insert(ops[0], ValType::Struct(ops[1..].to_vec())); } }
            OP_TYPE_IMAGE => { if !ops.is_empty() { types.insert(ops[0], ValType::Image); } }
            OP_TYPE_SAMPLER => { if !ops.is_empty() { types.insert(ops[0], ValType::Sampler); } }
            OP_TYPE_SAMPLED_IMAGE => { if !ops.is_empty() { types.insert(ops[0], ValType::SampledImage); } }
            OP_TYPE_POINTER => { if ops.len() >= 3 { types.insert(ops[0], ValType::Ptr(ops[1], ops[2])); } }
            OP_TYPE_FUNCTION => { if !ops.is_empty() { types.insert(ops[0], ValType::Fn); } }
            OP_CONSTANT_TRUE | OP_CONSTANT_FALSE | OP_CONSTANT | OP_CONSTANT_COMPOSITE | OP_SPEC_CONSTANT | OP_SPEC_CONSTANT_COMPOSITE => {
                if ops.len() >= 2 {
                    val_types.insert(ops[1], ops[0]);
                }
            }
            OP_VARIABLE => {
                if ops.len() >= 3 {
                    let ptr_ty = ops[0];
                    let var_id = ops[1];
                    let sc = ops[2];
                    val_types.insert(var_id, ptr_ty);
                    // Reject non-builtin Bool Input/Output variables
                    if (sc == SC_INPUT || sc == SC_OUTPUT) && !builtins.contains_key(&var_id) {
                        if let Some(ValType::Ptr(_, pointee)) = types.get(&ptr_ty) {
                            if matches!(types.get(pointee), Some(ValType::Bool)) {
                                return Err(format!("non-builtin Bool interface var %{var_id}"));
                            }
                        }
                    }
                }
            }
            OP_FUNCTION => {
                in_func = true;
                after_term = false;
            }
            OP_FUNCTION_END => {
                in_func = false;
            }
            OP_LABEL => {
                after_term = false;
            }
            OP_STORE => {
                if in_func && after_term {
                    return Err("OpStore after block terminator".into());
                }
                if ops.len() >= 2 {
                    let ptr_id = ops[0];
                    let obj_id = ops[1];
                    let Some(&ptr_ty_id) = val_types.get(&ptr_id) else {
                        return Err(format!("OpStore to undefined ptr %{ptr_id}"));
                    };
                    let Some(&ValType::Ptr(_, pointee_ty)) = types.get(&ptr_ty_id) else {
                        return Err(format!("OpStore target %{ptr_id} is not a pointer"));
                    };
                    let Some(&obj_ty) = val_types.get(&obj_id) else {
                        return Err(format!("OpStore of undefined value %{obj_id}"));
                    };
                    if obj_ty != pointee_ty {
                        return Err(format!(
                            "OpStore type mismatch: ptr %{ptr_id} expects {:?} (%{pointee_ty}), got {:?} (%{obj_ty})",
                            types.get(&pointee_ty),
                            types.get(&obj_ty)
                        ));
                    }
                }
            }
            OP_LOAD => {
                if ops.len() >= 3 {
                    let res_ty = ops[0];
                    let res_id = ops[1];
                    let ptr_id = ops[2];
                    let Some(&ptr_ty_id) = val_types.get(&ptr_id) else {
                        return Err(format!("OpLoad from undefined ptr %{ptr_id}"));
                    };
                    let Some(&ValType::Ptr(_, pointee_ty)) = types.get(&ptr_ty_id) else {
                        return Err(format!("OpLoad target %{ptr_id} is not a pointer"));
                    };
                    if res_ty != pointee_ty {
                        return Err(format!(
                            "OpLoad type mismatch: ptr %{ptr_id} has {:?}, result asks {:?}",
                            types.get(&pointee_ty),
                            types.get(&res_ty)
                        ));
                    }
                    val_types.insert(res_id, res_ty);
                }
            }
            OP_SELECT => {
                if ops.len() >= 5 {
                    let res_ty = ops[0];
                    let res_id = ops[1];
                    let cond_id = ops[2];
                    let a_id = ops[3];
                    let b_id = ops[4];
                    if val_types.get(&a_id) != Some(&res_ty) || val_types.get(&b_id) != Some(&res_ty) {
                        return Err(format!("OpSelect %{res_id} operand type mismatch"));
                    }
                    let cond_ty = val_types.get(&cond_id).and_then(|t| types.get(t));
                    match types.get(&res_ty) {
                        Some(ValType::Vec(_, n)) => {
                            let ok = matches!(cond_ty, Some(ValType::Vec(elem, cn)) if cn == n && matches!(types.get(elem), Some(ValType::Bool)));
                            if !ok {
                                return Err(format!("OpSelect %{res_id} on vec{n} requires bvec{n} condition, got {cond_ty:?}"));
                            }
                        }
                        Some(ValType::Bool | ValType::Int(_, _) | ValType::Float(_)) => {
                            if !matches!(cond_ty, Some(ValType::Bool)) {
                                return Err(format!("OpSelect %{res_id} on scalar requires Bool condition, got {cond_ty:?}"));
                            }
                        }
                        other => {
                            return Err(format!("OpSelect %{res_id} on non-scalar/vec type {other:?}"));
                        }
                    }
                    val_types.insert(res_id, res_ty);
                }
            }
            OP_LOGICAL_NOT => {
                if ops.len() >= 3 {
                    let res_ty = ops[0];
                    let res_id = ops[1];
                    let x_id = ops[2];
                    if val_types.get(&x_id) != Some(&res_ty) {
                        return Err(format!("OpLogicalNot %{res_id} type mismatch"));
                    }
                    val_types.insert(res_id, res_ty);
                }
            }
            OP_FADD | OP_FSUB | OP_FMUL | OP_FDIV | OP_FREM => {
                if ops.len() >= 4 {
                    let res_ty = ops[0];
                    let res_id = ops[1];
                    let is_flt = match types.get(&res_ty) {
                        Some(ValType::Float(_)) => true,
                        Some(ValType::Vec(e, _)) => matches!(types.get(e), Some(ValType::Float(_))),
                        _ => false,
                    };
                    if !is_flt || val_types.get(&ops[2]) != Some(&res_ty) || val_types.get(&ops[3]) != Some(&res_ty) {
                        return Err(format!("float binary op={op} %{res_id} type mismatch (res={:?})", types.get(&res_ty)));
                    }
                    val_types.insert(res_id, res_ty);
                }
            }
            OP_IADD | OP_ISUB | OP_IMUL | OP_UDIV | OP_SDIV | OP_UMOD | OP_SREM
            | OP_BITWISE_AND | OP_BITWISE_OR | OP_BITWISE_XOR
            | OP_SHIFT_LEFT_LOGICAL | OP_SHIFT_RIGHT_LOGICAL | OP_SHIFT_RIGHT_ARITHMETIC => {
                if ops.len() >= 4 {
                    let res_ty = ops[0];
                    let res_id = ops[1];
                    let is_int = match types.get(&res_ty) {
                        Some(ValType::Int(_, _)) => true,
                        Some(ValType::Vec(e, _)) => matches!(types.get(e), Some(ValType::Int(_, _))),
                        _ => false,
                    };
                    if !is_int {
                        return Err(format!("int binary op={op} %{res_id} requires Int/ivec, got {:?}", types.get(&res_ty)));
                    }
                    val_types.insert(res_id, res_ty);
                }
            }
            OP_FNEGATE => {
                if ops.len() >= 3 {
                    let res_ty = ops[0];
                    let res_id = ops[1];
                    let is_flt = match types.get(&res_ty) {
                        Some(ValType::Float(_)) => true,
                        Some(ValType::Vec(e, _)) => matches!(types.get(e), Some(ValType::Float(_))),
                        _ => false,
                    };
                    if !is_flt || val_types.get(&ops[2]) != Some(&res_ty) {
                        return Err(format!("OpFNegate %{res_id} invalid type {:?}", types.get(&res_ty)));
                    }
                    val_types.insert(res_id, res_ty);
                }
            }
            OP_BRANCH_CONDITIONAL => {
                if ops.len() >= 3 {
                    let cond_ty = val_types.get(&ops[0]).and_then(|t| types.get(t));
                    if !matches!(cond_ty, Some(ValType::Bool)) {
                        return Err(format!("OpBranchConditional requires Bool, got {cond_ty:?}"));
                    }
                }
                after_term = true;
            }
            OP_BRANCH | OP_RETURN | OP_KILL => {
                after_term = true;
            }
            OP_SELECTION_MERGE | OP_LOOP_MERGE | OP_IMAGE_WRITE | OP_NAME | OP_MEMBER_DECORATE
            | OP_ENTRY_POINT | OP_EXECUTION_MODE | OP_CAPABILITY | OP_MEMORY_MODEL
            | OP_EXT_INST_IMPORT => {}
            _ => {
                // Any other result-producing instruction: ops[0]=ResultType, ops[1]=ResultId
                if ops.len() >= 2 && types.contains_key(&ops[0]) {
                    if ops[1] == 0 || ops[1] >= bound {
                        return Err(format!("SPIR-V result id %{} out of bound {bound}", ops[1]));
                    }
                    val_types.insert(ops[1], ops[0]);
                }
            }
        }
    }

    // Check for duplicate (set, binding) pairs across resource variables
    let mut seen_bindings: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
    for (&var_id, &b) in &bindings {
        let s = sets.get(&var_id).copied().unwrap_or(0);
        if !seen_bindings.insert((s, b)) {
            return Err(format!("duplicate descriptor (set={s}, binding={b}) on var %{var_id}"));
        }
    }

    Ok(())
}
