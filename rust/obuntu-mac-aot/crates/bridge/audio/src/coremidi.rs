//! CoreMIDI (`MIDIClient*`, `MIDIPort*`, `MIDIGetSource/Destination`, `MIDIEventList*`,
//! `MIDIObjectGet*Property`) C ABI implementation.

use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};

pub type MIDIObjectRef = u32;
pub type MIDIClientRef = u32;
pub type MIDIPortRef = u32;
pub type MIDIEndpointRef = u32;
pub type MIDIProtocolID = u32;
pub type MIDITimeStamp = u64;

pub const K_MIDI_PROTOCOL_1_0: MIDIProtocolID = 1;
pub const K_MIDI_PROTOCOL_2_0: MIDIProtocolID = 2;

const MIDI_SOURCE_DEFAULT_ID: MIDIEndpointRef = 1001;
const MIDI_DEST_DEFAULT_ID: MIDIEndpointRef = 2001;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MIDIEventPacket {
    pub time_stamp: MIDITimeStamp,
    pub word_count: u32,
    pub words: [u32; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MIDIEventList {
    pub protocol: MIDIProtocolID,
    pub num_packets: u32,
    pub packet: [MIDIEventPacket; 1],
}

struct MidiObjectMeta {
    name: String,
    manufacturer: String,
    model: String,
    protocol: MIDIProtocolID,
    int_props: HashMap<String, i32>,
    str_props: HashMap<String, String>,
}

struct MidiState {
    next_id: u32,
    objects: HashMap<MIDIObjectRef, MidiObjectMeta>,
    sources: Vec<MIDIEndpointRef>,
    destinations: Vec<MIDIEndpointRef>,
    connections: Vec<(MIDIPortRef, MIDIEndpointRef, usize)>,
    packets_sent: u64,
}

impl MidiState {
    fn new() -> Self {
        let mut objects = HashMap::new();
        objects.insert(
            MIDI_SOURCE_DEFAULT_ID,
            MidiObjectMeta {
                name: "Obuntu Virtual MIDI In".to_owned(),
                manufacturer: "Obuntu".to_owned(),
                model: "PipeWire MIDI".to_owned(),
                protocol: K_MIDI_PROTOCOL_1_0,
                int_props: HashMap::new(),
                str_props: HashMap::new(),
            },
        );
        objects.insert(
            MIDI_DEST_DEFAULT_ID,
            MidiObjectMeta {
                name: "Obuntu Virtual MIDI Out".to_owned(),
                manufacturer: "Obuntu".to_owned(),
                model: "PipeWire MIDI".to_owned(),
                protocol: K_MIDI_PROTOCOL_1_0,
                int_props: HashMap::new(),
                str_props: HashMap::new(),
            },
        );
        Self {
            next_id: 3001,
            objects,
            sources: vec![MIDI_SOURCE_DEFAULT_ID],
            destinations: vec![MIDI_DEST_DEFAULT_ID],
            connections: Vec::new(),
            packets_sent: 0,
        }
    }

    fn alloc_object(&mut self, name: String, protocol: MIDIProtocolID) -> MIDIObjectRef {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(3001);
        self.objects.insert(
            id,
            MidiObjectMeta {
                name,
                manufacturer: "Obuntu".to_owned(),
                model: "CoreMIDI Bridge".to_owned(),
                protocol,
                int_props: HashMap::new(),
                str_props: HashMap::new(),
            },
        );
        id
    }
}

static MIDI_STATE: OnceLock<Mutex<MidiState>> = OnceLock::new();
fn midi_state() -> &'static Mutex<MidiState> {
    MIDI_STATE.get_or_init(|| Mutex::new(MidiState::new()))
}

fn cfstr_to_string(ptr: *const c_void, fallback: &str) -> String {
    if ptr.is_null() {
        return fallback.to_owned();
    }
    if let Some(s) = nsstring_to_string(ptr) {
        return s;
    }
    let addr = ptr as usize;
    if addr >= 0x1000 {
        let s = unsafe { CStr::from_ptr(ptr as *const c_char).to_string_lossy().into_owned() };
        if !s.is_empty() {
            return s;
        }
    }
    fallback.to_owned()
}

pub extern "C" fn midi_client_create(
    name: *const c_void,
    _notify_proc: *const c_void,
    _notify_ref_con: *mut c_void,
    out_client: *mut MIDIClientRef,
) -> i32 {
    if out_client.is_null() {
        return -50;
    }
    let client_name = cfstr_to_string(name, "ObuntuMIDIClient");
    let id = midi_state().lock().unwrap().alloc_object(client_name, K_MIDI_PROTOCOL_1_0);
    unsafe { *out_client = id; }
    0
}

pub extern "C" fn midi_client_dispose(client: MIDIClientRef) -> i32 {
    if client == 0 {
        return -10834; // kMIDIInvalidClient
    }
    let mut st = midi_state().lock().unwrap();
    st.objects.remove(&client);
    0
}

pub extern "C" fn midi_get_number_of_sources() -> usize {
    midi_state().lock().unwrap().sources.len()
}

pub extern "C" fn midi_get_number_of_destinations() -> usize {
    midi_state().lock().unwrap().destinations.len()
}

pub extern "C" fn midi_get_source(source_index0: usize) -> MIDIEndpointRef {
    midi_state()
        .lock()
        .unwrap()
        .sources
        .get(source_index0)
        .copied()
        .unwrap_or(0)
}

pub extern "C" fn midi_get_destination(dest_index0: usize) -> MIDIEndpointRef {
    midi_state()
        .lock()
        .unwrap()
        .destinations
        .get(dest_index0)
        .copied()
        .unwrap_or(0)
}

pub extern "C" fn midi_input_port_create_with_protocol(
    client: MIDIClientRef,
    port_name: *const c_void,
    protocol: MIDIProtocolID,
    out_port: *mut MIDIPortRef,
    _receive_block: *const c_void,
) -> i32 {
    if client == 0 || out_port.is_null() {
        return -50;
    }
    let name = cfstr_to_string(port_name, "ObuntuMIDIInputPort");
    let id = midi_state().lock().unwrap().alloc_object(name, protocol);
    unsafe { *out_port = id; }
    0
}

pub extern "C" fn midi_output_port_create(
    client: MIDIClientRef,
    port_name: *const c_void,
    out_port: *mut MIDIPortRef,
) -> i32 {
    if client == 0 || out_port.is_null() {
        return -50;
    }
    let name = cfstr_to_string(port_name, "ObuntuMIDIOutputPort");
    let id = midi_state().lock().unwrap().alloc_object(name, K_MIDI_PROTOCOL_1_0);
    unsafe { *out_port = id; }
    0
}

pub extern "C" fn midi_port_connect_source(
    port: MIDIPortRef,
    source: MIDIEndpointRef,
    conn_ref_con: *mut c_void,
) -> i32 {
    if port == 0 || source == 0 {
        return -50;
    }
    midi_state()
        .lock()
        .unwrap()
        .connections
        .push((port, source, conn_ref_con as usize));
    0
}

pub extern "C" fn midi_event_list_init(
    evtlist: *mut MIDIEventList,
    protocol: MIDIProtocolID,
) -> *mut MIDIEventPacket {
    if evtlist.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        (*evtlist).protocol = protocol;
        (*evtlist).num_packets = 0;
        (*evtlist).packet.as_mut_ptr()
    }
}

pub extern "C" fn midi_event_list_add(
    evtlist: *mut MIDIEventList,
    list_size: usize,
    cur_packet: *mut MIDIEventPacket,
    time: MIDITimeStamp,
    word_count: usize,
    words: *const u32,
) -> *mut MIDIEventPacket {
    if evtlist.is_null() || cur_packet.is_null() || word_count > 64 || (word_count > 0 && words.is_null()) {
        return std::ptr::null_mut();
    }
    let base = evtlist as usize;
    let cur = cur_packet as usize;
    if cur < base {
        return std::ptr::null_mut();
    }
    // MIDIEventPacket header: timeStamp (8 bytes) + wordCount (4 bytes) = 12 bytes
    let packet_bytes = 12usize + word_count * 4;
    let offset = cur - base;
    if offset.saturating_add(packet_bytes) > list_size {
        return std::ptr::null_mut();
    }
    unsafe {
        (*cur_packet).time_stamp = time;
        (*cur_packet).word_count = word_count as u32;
        if word_count > 0 {
            std::ptr::copy_nonoverlapping(words, (*cur_packet).words.as_mut_ptr(), word_count);
        }
        (*evtlist).num_packets = (*evtlist).num_packets.saturating_add(1);
        (cur_packet as *mut u8).add(packet_bytes) as *mut MIDIEventPacket
    }
}

pub extern "C" fn midi_send_event_list(
    port: MIDIPortRef,
    dest: MIDIEndpointRef,
    evtlist: *const MIDIEventList,
) -> i32 {
    if port == 0 || dest == 0 || evtlist.is_null() {
        return -50;
    }
    let pkts = unsafe { (*evtlist).num_packets } as u64;
    midi_state().lock().unwrap().packets_sent += pkts;
    0
}

pub extern "C" fn midi_object_get_integer_property(
    obj: MIDIObjectRef,
    property_id: *const c_void,
    out_value: *mut i32,
) -> i32 {
    if obj == 0 || out_value.is_null() {
        return -50;
    }
    let key = cfstr_to_string(property_id, "");
    let st = midi_state().lock().unwrap();
    let Some(meta) = st.objects.get(&obj) else {
        return -10835; // kMIDIObjectNotFound / unknown
    };
    let val = if let Some(&v) = meta.int_props.get(&key) {
        v
    } else {
        match key.as_str() {
            "uniqueID" => obj as i32,
            "protocolID" => meta.protocol as i32,
            "offline" | "private" | "isEmbeddedEntity" | "advanceScheduleTimeMuSec" => 0,
            _ => 0,
        }
    };
    unsafe { *out_value = val; }
    0
}

pub extern "C" fn midi_object_get_string_property(
    obj: MIDIObjectRef,
    property_id: *const c_void,
    out_str: *mut *mut c_void,
) -> i32 {
    if obj == 0 || out_str.is_null() {
        return -50;
    }
    let key = cfstr_to_string(property_id, "name");
    let resolved = {
        let st = midi_state().lock().unwrap();
        let Some(meta) = st.objects.get(&obj) else {
            return -10835;
        };
        if let Some(s) = meta.str_props.get(&key) {
            s.clone()
        } else {
            match key.as_str() {
                "name" | "displayName" => meta.name.clone(),
                "manufacturer" => meta.manufacturer.clone(),
                "model" => meta.model.clone(),
                "driverOwner" => "Obuntu".to_owned(),
                _ => meta.name.clone(),
            }
        }
    };
    init_foundation_classes();
    unsafe {
        *out_str = nsstring_from_str(&resolved);
    }
    0
}

pub fn register_coremidi_symbols(syms: &mut HashMap<&'static str, usize>) {
    let entries: [(&'static str, usize); 14] = [
        ("_MIDIClientCreate", midi_client_create as *const () as usize),
        ("_MIDIClientDispose", midi_client_dispose as *const () as usize),
        ("_MIDIGetNumberOfSources", midi_get_number_of_sources as *const () as usize),
        ("_MIDIGetNumberOfDestinations", midi_get_number_of_destinations as *const () as usize),
        ("_MIDIGetSource", midi_get_source as *const () as usize),
        ("_MIDIGetDestination", midi_get_destination as *const () as usize),
        ("_MIDIInputPortCreateWithProtocol", midi_input_port_create_with_protocol as *const () as usize),
        ("_MIDIOutputPortCreate", midi_output_port_create as *const () as usize),
        ("_MIDIPortConnectSource", midi_port_connect_source as *const () as usize),
        ("_MIDIEventListInit", midi_event_list_init as *const () as usize),
        ("_MIDIEventListAdd", midi_event_list_add as *const () as usize),
        ("_MIDISendEventList", midi_send_event_list as *const () as usize),
        ("_MIDIObjectGetIntegerProperty", midi_object_get_integer_property as *const () as usize),
        ("_MIDIObjectGetStringProperty", midi_object_get_string_property as *const () as usize),
    ];
    for (k, v) in entries {
        syms.insert(k, v);
    }
}
