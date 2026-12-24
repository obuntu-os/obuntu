//! Swift 6 `Network.framework` structured-concurrency types and builders
//! (`NWEndpoint`, `NWEndpoint.Host`, `NWEndpoint.Port`, `IPv6Address`, `NWError`,
//! `TCP`, `TCP.Metadata`, `NWParametersBuilder`, `NWParametersProvider`,
//! `ProtocolStackBuilder`, `NetworkListener`, `NetworkConnection`, `NetworkChannel`).
//!
//! Kept in a separate module from [`crate::network`] (`NWPathMonitor` / `NWPath` / `NWInterface`).

use crate::codable::enums::{self, Payload};
use crate::concurrency::{async_symbol, finish_with};
use crate::conformance;
use crate::gtype;
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_with_requirements, intern_mangled_type,
    MetadataResponse, KIND_STRUCT,
};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

struct NetV2Types {
    module: u64,
    port_meta: u64,
    port_desc: u64,
    ipv6_meta: u64,
    ipv6_desc: u64,
    host_meta: u64,
    host_desc: u64,
    endpoint_meta: u64,
    endpoint_desc: u64,
    nw_error_meta: u64,
    nw_error_desc: u64,
    nw_error_err_mc: u64,
    tcp_meta: u64,
    tcp_desc: u64,
    tcp_meta_meta: u64,
    tcp_meta_desc: u64,
    tcp_one_to_one_wp: u64,
    tcp_proto_opts_wp: u64,
    tcp_stream_wp: u64,
    params_builder_desc: u64,
    params_builder_provider_mc: u64,
    listener_desc: u64,
    listener_state_desc: u64,
    connection_desc: u64,
}

static NET_V2: OnceLock<NetV2Types> = OnceLock::new();
static CASE_0: u32 = 0;
static CASE_1: u32 = 1;
static CASE_2: u32 = 2;

fn build_params_builder(desc: *const c_void, key: &[usize]) -> *const c_void {
    crate::tuple_meta::host_struct_metadata(desc, key, &[known_type("Si") as usize, known_type("Si") as usize])
}

fn build_listener_class(desc: *const c_void, key: &[usize]) -> *const c_void {
    let md = crate::metadata::swift_allocateGenericClassMetadata(desc, key.as_ptr() as *const *const c_void, std::ptr::null());
    unsafe { *((md as *mut u8).add(0x30) as *mut u32) = 48 };
    md
}

fn build_listener_state(desc: *const c_void, key: &[usize]) -> *const c_void {
    crate::tuple_meta::host_enum_metadata(desc, key, &[known_type("Si") as usize], 1)
}

fn types() -> &'static NetV2Types {
    NET_V2.get_or_init(|| {
        let module = gtype::module_descriptor("Network");

        let port_desc = alloc_nominal_descriptor(0x0000_0051, "Port") as u64;
        let (port_meta, _) = intern_mangled_type(
            "7Network10NWEndpointO4PortV",
            KIND_STRUCT,
            8,
            8,
            port_desc as *const c_void,
        );
        let port_meta = port_meta as u64;

        let ipv6_desc = alloc_nominal_descriptor(0x0000_0051, "IPv6Address") as u64;
        let (ipv6_meta, _) = intern_mangled_type(
            "7Network11IPv6AddressV",
            KIND_STRUCT,
            16,
            8,
            ipv6_desc as *const c_void,
        );
        let ipv6_meta = ipv6_meta as u64;

        // NWEndpoint.Host: case ipv6(IPv6Address) (tag 0)
        let host_meta = enums::define(
            module,
            "Host",
            "7Network10NWEndpointO4HostO",
            &[Payload::Of(ipv6_meta)],
            0,
        );
        let host_desc = descriptor_of(host_meta);

        // NWEndpoint: case hostPort(Host, Port) (tag 0)
        let host_port_tuple = tuple(&[host_meta, port_meta]);
        let endpoint_meta = enums::define(
            module,
            "NWEndpoint",
            "7Network10NWEndpointO",
            &[Payload::Of(host_port_tuple)],
            0,
        );
        let endpoint_desc = descriptor_of(endpoint_meta);

        // NWError: case posix(POSIXErrorCode = Int32) (tag 0)
        let nw_error_meta = enums::define(
            module,
            "NWError",
            "7Network7NWErrorO",
            &[Payload::Of(known_type("s5Int32V"))],
            0,
        );
        let nw_error_desc = descriptor_of(nw_error_meta);
        let nw_error_err_mc = conformance::define(nw_error_desc, known_protocol("s5ErrorP"), None, |_| Vec::new());

        let tcp_desc = alloc_nominal_descriptor(0x0000_0051, "TCP") as u64;
        let (tcp_meta, _) = intern_mangled_type(
            "7Network3TCPV",
            KIND_STRUCT,
            24,
            8,
            tcp_desc as *const c_void,
        );
        let tcp_meta = tcp_meta as u64;

        let tcp_meta_desc = alloc_nominal_descriptor(0x0000_0051, "Metadata") as u64;
        let (tcp_meta_meta, _) = intern_mangled_type(
            "7Network3TCPV8MetadataV",
            KIND_STRUCT,
            8,
            8,
            tcp_meta_desc as *const c_void,
        );
        let tcp_meta_meta = tcp_meta_meta as u64;

        let (proto_one_to_one, _) = alloc_protocol_with_requirements("OneToOneProtocol", &[], &[]);
        let (proto_opts, _) = alloc_protocol_with_requirements("NetworkProtocolOptions", &[], &[]);
        let (proto_stream, _) = alloc_protocol_with_requirements("StreamProtocol", &[], &[]);
        let (proto_provider, _) = alloc_protocol_with_requirements("NWParametersProvider", &[], &[]);

        let _tcp_one_to_one_mc = conformance::define(tcp_desc, proto_one_to_one as u64, None, |_| Vec::new());
        let _tcp_proto_opts_mc = conformance::define(tcp_desc, proto_opts as u64, None, |_| Vec::new());
        let _tcp_stream_mc = conformance::define(tcp_desc, proto_stream as u64, None, |_| Vec::new());
        let tcp_one_to_one_wp = conforms(tcp_meta, proto_one_to_one as u64);
        let tcp_proto_opts_wp = conforms(tcp_meta, proto_opts as u64);
        let tcp_stream_wp = conforms(tcp_meta, proto_stream as u64);

        let params_builder_desc = gtype::struct_descriptor(
            module,
            "NWParametersBuilder",
            2,
            &[],
            2,
            build_params_builder,
        );
        let params_builder_provider_mc = conformance::define(
            params_builder_desc,
            proto_provider as u64,
            None,
            |_| Vec::new(),
        );

        let listener_desc = gtype::class_descriptor(
            module,
            "NetworkListener",
            1,
            &[],
            build_listener_class,
        );
        let listener_state_desc = gtype::enum_descriptor(
            listener_desc,
            "State",
            1,
            &[],
            [2, 1],
            build_listener_state,
        );
        let connection_desc = gtype::class_descriptor(
            module,
            "NetworkConnection",
            1,
            &[],
            build_listener_class,
        );

        NetV2Types {
            module,
            port_meta,
            port_desc,
            ipv6_meta,
            ipv6_desc,
            host_meta,
            host_desc,
            endpoint_meta,
            endpoint_desc,
            nw_error_meta,
            nw_error_desc,
            nw_error_err_mc,
            tcp_meta,
            tcp_desc,
            tcp_meta_meta,
            tcp_meta_desc,
            tcp_one_to_one_wp,
            tcp_proto_opts_wp,
            tcp_stream_wp,
            params_builder_desc,
            params_builder_provider_mc,
            listener_desc,
            listener_state_desc,
            connection_desc,
        }
    })
}

// --- Metadata accessors ---

extern "C" fn ma_port(_req: usize) -> MetadataResponse {
    MetadataResponse { value: types().port_meta as *const c_void, state: 0 }
}
extern "C" fn ma_host(_req: usize) -> MetadataResponse {
    MetadataResponse { value: types().host_meta as *const c_void, state: 0 }
}
extern "C" fn ma_endpoint(_req: usize) -> MetadataResponse {
    MetadataResponse { value: types().endpoint_meta as *const c_void, state: 0 }
}
extern "C" fn ma_nw_error(_req: usize) -> MetadataResponse {
    MetadataResponse { value: types().nw_error_meta as *const c_void, state: 0 }
}
extern "C" fn ma_tcp(_req: usize) -> MetadataResponse {
    MetadataResponse { value: types().tcp_meta as *const c_void, state: 0 }
}
extern "C" fn ma_tcp_meta(_req: usize) -> MetadataResponse {
    MetadataResponse { value: types().tcp_meta_meta as *const c_void, state: 0 }
}

// --- Entry points ---

// NWEndpoint.Port.init?(rawValue: UInt16) -> Port? (indirect return into Optional<Port>)
extern "C" fn body_port_init_raw(f: &mut SwiftFrame) {
    let raw = f.arg(0) as u16;
    let port_md = types().port_meta;
    if raw == 0 {
        store_nil(port_md, f.indirect, true);
    } else {
        wr64(f.indirect, raw as u64);
        store_nil(port_md, f.indirect, false);
    }
}
crate::swift_entry!(obuntu_aot_nw_port_init_raw, body_port_init_raw);

// IPv6Address.any (indirect 16B zero address)
extern "C" fn body_ipv6_any(f: &mut SwiftFrame) {
    wr64(f.indirect, 0);
    wr64(f.indirect + 8, 0);
}
crate::swift_entry!(obuntu_aot_nw_ipv6_any, body_ipv6_any);

// TCP.init()
extern "C" fn body_tcp_init(f: &mut SwiftFrame) {
    wr64(f.indirect, 0);
    wr64(f.indirect + 8, 0);
    wr64(f.indirect + 16, 0);
}
crate::swift_entry!(obuntu_aot_nw_tcp_init, body_tcp_init);

// TCP.persistTimeout(_:) / retransmitConnectionDropTime(_:) / keepalive(...) -> TCP
extern "C" fn body_tcp_copy_self(f: &mut SwiftFrame) {
    if f.self_ >= 0x1000 && f.indirect >= 0x1000 {
        wr64(f.indirect, rd64(f.self_));
        wr64(f.indirect + 8, rd64(f.self_ + 8));
        wr64(f.indirect + 16, rd64(f.self_ + 16));
    }
}
crate::swift_entry!(obuntu_aot_nw_tcp_copy_self, body_tcp_copy_self);

// TCP.Metadata.endOfStream -> Bool
extern "C" fn body_tcp_meta_eos(f: &mut SwiftFrame) {
    f.ret1(1);
}
crate::swift_entry!(obuntu_aot_nw_tcp_meta_eos, body_tcp_meta_eos);

// NWParametersBuilder.init(_: () -> (T, repeat each U))
extern "C" fn body_params_builder_init(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, 0);
    }
}
crate::swift_entry!(obuntu_aot_nw_params_builder_init, body_params_builder_init);

// NWParametersProvider.localEndpoint(_:) / requiredInterfaceType(_:) -> Self
// Generic extension: f.self_ = &Self, f.indirect = &out Self, arg0 = value, arg1 = Self.Type
extern "C" fn body_provider_pass_self(f: &mut SwiftFrame) {
    let self_ty = f.arg(1);
    if f.indirect >= 0x1000 && f.self_ >= 0x1000 {
        if self_ty >= 0x1000 {
            init_copy(self_ty, f.indirect, f.self_);
        } else {
            wr64(f.indirect, rd64(f.self_));
            wr64(f.indirect + 8, rd64(f.self_ + 8));
        }
    }
}
crate::swift_entry!(obuntu_aot_nw_provider_pass_self, body_provider_pass_self);

// ProtocolStackBuilder.buildBlock(...)
extern "C" fn body_proto_stack_build_block(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 && f.arg(0) >= 0x1000 {
        wr64(f.indirect, rd64(f.arg(0)));
    }
}
crate::swift_entry!(obuntu_aot_nw_proto_stack_build_block, body_proto_stack_build_block);

// NetworkListener.init(for:using:) throws -> NetworkListener<T>
extern "C" fn body_listener_init(f: &mut SwiftFrame) {
    let md = if f.self_ >= 0x1000 {
        f.self_
    } else {
        gtype::access(types().listener_desc, [types().tcp_meta as usize, 0, 0]).value as u64
    };
    let obj = alloc_object(md, 48);
    wr64(obj + 16, 0);
    wr64(obj + 24, 0);
    f.error = 0;
    f.ret1(obj);
}
crate::swift_entry!(obuntu_aot_nw_listener_init, body_listener_init);

// NetworkListener.onStateUpdate(_:) -> Self
extern "C" fn body_listener_on_state_update(f: &mut SwiftFrame) {
    f.ret1(retain(f.self_));
}
crate::swift_entry!(obuntu_aot_nw_listener_on_state_update, body_listener_on_state_update);

// NetworkListener.run(_:) async throws
extern "C" fn body_listener_run(f: &mut SwiftFrame) {
    finish_with(f.async_ctx, &[]);
}
crate::swift_async_entry!(obuntu_aot_nw_listener_run, body_listener_run);

// NetworkChannel.send(_:endOfStream:metadata:) async throws
extern "C" fn body_channel_send(f: &mut SwiftFrame) {
    finish_with(f.async_ctx, &[]);
}
crate::swift_async_entry!(obuntu_aot_nw_channel_send, body_channel_send);

// NetworkChannel.receive(atLeast:atMost:) async throws -> (content: Data, metadata: Metadata)
extern "C" fn body_channel_receive(f: &mut SwiftFrame) {
    finish_with(f.async_ctx, &[0, 0]);
}
crate::swift_async_entry!(obuntu_aot_nw_channel_receive, body_channel_receive);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let t = types();
    let _ = t.module;

    syms.insert("_$s7Network10NWEndpointO4PortVMa", ma_port as *const () as usize);
    syms.insert("_$s7Network10NWEndpointO4PortVMn", t.port_desc as usize);
    syms.insert("_$s7Network10NWEndpointO4PortVN", t.port_meta as usize);
    syms.insert(
        "_$s7Network10NWEndpointO4PortV8rawValueAESgs6UInt16V_tcfC",
        crate::swift_entry_addr!(obuntu_aot_nw_port_init_raw),
    );

    syms.insert("_$s7Network11IPv6AddressVMn", t.ipv6_desc as usize);
    syms.insert("_$s7Network11IPv6AddressVN", t.ipv6_meta as usize);
    syms.insert(
        "_$s7Network11IPv6AddressV3anyACvgZ",
        crate::swift_entry_addr!(obuntu_aot_nw_ipv6_any),
    );

    syms.insert("_$s7Network10NWEndpointO4HostOMa", ma_host as *const () as usize);
    syms.insert("_$s7Network10NWEndpointO4HostOMn", t.host_desc as usize);
    syms.insert("_$s7Network10NWEndpointO4HostO4ipv6yAeA11IPv6AddressVcAEmFWC", &raw const CASE_0 as usize);

    syms.insert("_$s7Network10NWEndpointOMa", ma_endpoint as *const () as usize);
    syms.insert("_$s7Network10NWEndpointOMn", t.endpoint_desc as usize);
    syms.insert("_$s7Network10NWEndpointO8hostPortyA2C4HostO_AC0D0VtcACmFWC", &raw const CASE_0 as usize);

    syms.insert("_$s7Network7NWErrorOMa", ma_nw_error as *const () as usize);
    syms.insert("_$s7Network7NWErrorOMn", t.nw_error_desc as usize);
    syms.insert("_$s7Network7NWErrorO5posixyAC6Darwin14POSIXErrorCodeOcACmFWC", &raw const CASE_0 as usize);
    syms.insert("_$s7Network7NWErrorOs5ErrorAAMc", t.nw_error_err_mc as usize);

    syms.insert("_$s7Network3TCPVMa", ma_tcp as *const () as usize);
    syms.insert("_$s7Network3TCPVMn", t.tcp_desc as usize);
    syms.insert("_$s7Network3TCPVN", t.tcp_meta as usize);
    syms.insert("_$s7Network3TCPV8MetadataVMa", ma_tcp_meta as *const () as usize);
    syms.insert("_$s7Network3TCPV8MetadataVMn", t.tcp_meta_desc as usize);
    syms.insert("_$s7Network3TCPV8MetadataV11endOfStreamSbvg", crate::swift_entry_addr!(obuntu_aot_nw_tcp_meta_eos));
    syms.insert("_$s7Network3TCPVACycfC", crate::swift_entry_addr!(obuntu_aot_nw_tcp_init));
    syms.insert("_$s7Network3TCPV14persistTimeoutyACs6UInt32VF", crate::swift_entry_addr!(obuntu_aot_nw_tcp_copy_self));
    syms.insert("_$s7Network3TCPV28retransmitConnectionDropTimeyACs6UInt32VF", crate::swift_entry_addr!(obuntu_aot_nw_tcp_copy_self));
    syms.insert("_$s7Network3TCPV9keepalive17idleTimeInSeconds5count08intervalfG0ACs6UInt32V_A2ItF", crate::swift_entry_addr!(obuntu_aot_nw_tcp_copy_self));
    syms.insert("_$s7Network3TCPVAA05OneToC8ProtocolAAWP", t.tcp_one_to_one_wp as usize);
    syms.insert("_$s7Network3TCPVAA0A15ProtocolOptionsAAWP", t.tcp_proto_opts_wp as usize);
    syms.insert("_$s7Network3TCPVAA14StreamProtocolAAWP", t.tcp_stream_wp as usize);

    syms.insert("_$s7Network19NWParametersBuilderVMn", t.params_builder_desc as usize);
    syms.insert("_$s7Network19NWParametersBuilderVyACyxq_q_Qp_QPGx_q_q_QptyXEcfC", crate::swift_entry_addr!(obuntu_aot_nw_params_builder_init));
    syms.insert("_$s7Network19NWParametersBuilderVyxq_q_Qp_QPGAA0B8ProviderAAMc", t.params_builder_provider_mc as usize);
    syms.insert("_$s7Network20NWParametersProviderPAAE13localEndpointyxAA10NWEndpointOSgF", crate::swift_entry_addr!(obuntu_aot_nw_provider_pass_self));
    syms.insert("_$s7Network20NWParametersProviderPAAE21requiredInterfaceTypeyxAA11NWInterfaceV0eF0OF", crate::swift_entry_addr!(obuntu_aot_nw_provider_pass_self));
    syms.insert("_$s7Network20ProtocolStackBuilderV10buildBlockyx_q_q_Qptx_q_q_QptFZ", crate::swift_entry_addr!(obuntu_aot_nw_proto_stack_build_block));

    syms.insert("_$s7Network0A8ListenerCMn", t.listener_desc as usize);
    syms.insert("_$s7Network0A8ListenerC5StateOMn", t.listener_state_desc as usize);
    syms.insert("_$s7Network0A8ListenerC5StateO6failedyAEyx_GAA7NWErrorOcAGmAA0A15ProtocolOptionsRzlFWC", &raw const CASE_0 as usize);
    syms.insert("_$s7Network0A8ListenerC5StateO7waitingyAEyx_GAA7NWErrorOcAGmAA0A15ProtocolOptionsRzlFWC", &raw const CASE_1 as usize);
    syms.insert("_$s7Network0A8ListenerC5StateO5readyyAEyx_GAGmAA0A15ProtocolOptionsRzlFWC", &raw const CASE_2 as usize);
    syms.insert("_$s7Network0A8ListenerC3for5usingACyxGAA0B8Provider_pSg_AA19NWParametersBuilderVyxyQPGtKcfC", crate::swift_entry_addr!(obuntu_aot_nw_listener_init));
    syms.insert("_$s7Network0A8ListenerC13onStateUpdateyACyxGXDyAE_AC0D0Oyx_GtYbYAcF", crate::swift_entry_addr!(obuntu_aot_nw_listener_on_state_update));
    syms.insert("_$s7Network0A10ConnectionCMn", t.connection_desc as usize);

    async_symbol(
        syms,
        "_$s7Network0A8ListenerCA2A05OneToC8ProtocolRzrlE3runyyyAA0A10ConnectionCyxGYaYbKYAcYaKF",
        crate::swift_entry_addr!(obuntu_aot_nw_listener_run),
    );
    async_symbol(
        syms,
        "_$s7Network0A7ChannelCA2A14StreamProtocolRzrlE4send_05endOfC08metadatayqd___SbSayAA18NWProtocolMetadataCGyXEtYaK10Foundation04DataD0Rd__lF",
        crate::swift_entry_addr!(obuntu_aot_nw_channel_send),
    );
    async_symbol(
        syms,
        "_$s7Network0A7ChannelCA2A14StreamProtocolRzrlE7receive7atLeast0F4Most10Foundation4DataV7content_8MetadataQz8metadatatSi_SitYaKF",
        crate::swift_entry_addr!(obuntu_aot_nw_channel_receive),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nw_endpoint_port_raw_value_and_ipv6_any() {
        let mut syms = HashMap::new();
        register_symbols(&mut syms);
        let init_port = syms["_$s7Network10NWEndpointO4PortV8rawValueAESgs6UInt16V_tcfC"] as u64;
        let port_md = types().port_meta;
        let mut buf = [0u64; 4];
        call(init_port, 0, buf.as_mut_ptr() as u64, &[8080]);
        assert!(!is_nil(port_md, buf.as_ptr() as u64));
        assert_eq!(buf[0], 8080);

        call(init_port, 0, buf.as_mut_ptr() as u64, &[0]);
        assert!(is_nil(port_md, buf.as_ptr() as u64));
    }
}
