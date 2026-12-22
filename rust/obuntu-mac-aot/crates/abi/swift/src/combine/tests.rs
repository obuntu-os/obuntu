//! Drives Combine through its exported symbols, with the registers compiled apps use, under
//! both the Intel and the Apple silicon calling convention.

use super::core::{lock, UNLIMITED};
use super::protocols::*;
use super::types::*;
use crate::heap::{swift_retainCount, SwiftHeapObject};
use crate::rt::*;
use crate::swiftcc::{swift_entry_body, SwiftFrame, SwiftReturn};
use crate::{arena, conformance, gtype, keypath, stdlib};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(crate) fn symbols() -> &'static HashMap<&'static str, usize> {
    static S: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    S.get_or_init(|| {
        let mut s = HashMap::new();
        crate::register_symbols(&mut s);
        s
    })
}
pub(crate) fn sym(name: &str) -> u64 {
    *symbols().get(name).unwrap_or_else(|| panic!("missing {name}")) as u64
}

/// A calling convention: how many integer arguments travel in registers.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Arch {
    Intel,
    Arm,
}
pub(crate) const BOTH: [Arch; 2] = [Arch::Intel, Arch::Arm];

impl Arch {
    pub(crate) fn call(self, name: &str, self_: u64, out: u64, args: &[u64]) -> SwiftReturn {
        self.call_fp(name, self_, out, args, &[])
    }
    pub(crate) fn call_fp(self, name: &str, self_: u64, out: u64, args: &[u64], fps: &[f64]) -> SwiftReturn {
        let f = sym(name);
        match self {
            Arch::Intel if args.len() <= 10 => call_fp(f, self_, out, args, fps),
            _ => {
                // What the translated code's bridge does: the frame, straight to the body.
                let regs = if matches!(self, Arch::Arm) { 8 } else { 6 };
                let stack: Vec<u64> = args.iter().copied().skip(regs).chain([0]).collect();
                let arg = |i: usize| args.get(i).copied().unwrap_or(0);
                let mut frame = SwiftFrame {
                    gpr: std::array::from_fn(arg),
                    gpr_ext: [arg(6), arg(7)],
                    indirect: out,
                    self_,
                    stack: stack.as_ptr() as u64,
                    arch: matches!(self, Arch::Arm) as u64,
                    ..Default::default()
                };
                for (x, v) in frame.xmm.iter_mut().zip(fps) {
                    *x = v.to_bits();
                }
                swift_entry_body(f as usize).expect("a Swift entry point")(&mut frame);
                SwiftReturn { ints: frame.ret, error: frame.error, fps: Default::default() }
            }
        }
    }
}

fn int() -> u64 {
    known_type("Si")
}
fn string() -> u64 {
    known_type("SS")
}
fn error() -> u64 {
    super::core::error_existential()
}

/// A value in its own memory, to be used where Swift passes an address.
struct Slot(super::core::Val);
impl Slot {
    fn uninit(md: u64, fill: impl FnOnce(u64)) -> Slot {
        Slot(super::core::Val::make(md, fill))
    }
    fn int(v: i64) -> Slot {
        Slot::uninit(int(), |p| wr64(p, v as u64))
    }
    fn at(&self) -> u64 {
        self.0.p()
    }
    /// The address of a value the callee takes over.
    fn given(self) -> u64 {
        let p = self.0.p();
        std::mem::forget(self);
        p
    }
}

/// A closure (+1 context) that records what it is given.
fn recorder<T: Send + 'static>(log: &Arc<Mutex<Vec<T>>>, read: fn(&SwiftFrame) -> T) -> (u64, u64) {
    let log = log.clone();
    swift_closure(move |f| lock(&log).push(read(f)))
}
fn new_log<T>() -> Arc<Mutex<Vec<T>>> {
    Arc::new(Mutex::new(Vec::new()))
}
fn read_int(f: &SwiftFrame) -> i64 {
    rd64(f.arg(0)) as i64
}
fn ints(log: &Arc<Mutex<Vec<i64>>>) -> Vec<i64> {
    lock(log).clone()
}

const SINK_VALUE: &str = "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE4sink12receiveValueAA14AnyCancellableCy6OutputQzc_tF";
const SINK: &str = "_$s7Combine9PublisherPAAE4sink17receiveCompletion0D5ValueAA14AnyCancellableCyAA11SubscribersO0E0Oy_7FailureQzGc_y6OutputQzctF";
const CANCEL: &str = "_$s7Combine14AnyCancellableC6cancelyyF";
const MAP: &str = "_$s7Combine9PublisherPAAE3mapyAA10PublishersO3MapVy_xqd__Gqd__6OutputQzclF";
const ERASE: &str = "_$s7Combine9PublisherPAAE010eraseToAnyB0AA0eB0Vy6OutputQz7FailureQzGyF";
const PASSTHROUGH: &str = "_$s7Combine18PassthroughSubjectC";
const CURRENT: &str = "_$s7Combine19CurrentValueSubjectC";

/// Metadata through a type's accessor, given its key arguments.
fn type_of(name: &str, key: &[u64]) -> u64 {
    let key: Vec<usize> = key.iter().map(|&k| k as usize).collect();
    crate::metadata::call_metadata_accessor(sym(&format!("{name}Ma")) as usize, &key).unwrap() as u64
}
fn error_table(ty: u64) -> u64 {
    conforms(ty, known_protocol("s5ErrorP"))
}

impl Arch {
    /// `sink(receiveValue:)` on the publisher at `p`: the cancellable (+1) and the values.
    fn sink(self, ty: u64, p: u64) -> (u64, Arc<Mutex<Vec<i64>>>) {
        let log = new_log();
        let (f, ctx) = recorder(&log, read_int);
        let c = self.call(SINK_VALUE, p, 0, &[f, ctx, ty, publisher_wt(ty)]).ints[0];
        release(ctx);
        (c, log)
    }
    /// A `PassthroughSubject<Int, failure>` and its type.
    fn passthrough(self, output: u64, failure: u64) -> (u64, u64) {
        let ty = type_of(PASSTHROUGH, &[output, failure, error_table(failure)]);
        (self.call(&format!("{PASSTHROUGH}ACyxq_GycfC"), ty, 0, &[]).ints[0], ty)
    }
    fn send(self, subject: u64, v: i64) {
        self.call(&format!("{PASSTHROUGH}4sendyyxF"), subject, 0, &[Slot::int(v).at()]);
    }
    fn finish(self, subject: u64, failure: u64) {
        let c = super::core::completion_to_swift(&super::core::Completion::Finished, failure);
        self.call(&format!("{PASSTHROUGH}4send10completionyAA11SubscribersO10CompletionOy_q_G_tF"), subject, 0, &[c.p()]);
    }
    /// Applies operator `name` to the publisher at `p`: `args`, then its types and tables.
    fn operator(self, name: &str, p: u64, result: u64, args: &[u64]) -> Slot {
        Slot::uninit(result, |out| {
            self.call(name, p, out, args);
        })
    }
    /// `[...].publisher`-like source of `values`, which never fails.
    fn sequence(self, values: &[i64]) -> (Slot, u64) {
        let vals: Vec<_> = values.iter().map(|&v| Slot::int(v).0).collect();
        let arr_ty = array_of(int());
        let arr = Slot::uninit(arr_ty, |p| wr64(p, super::sources::array_from(int(), &vals)));
        let ty = metadata_for(&super::sources::SEQUENCE, &[arr_ty, never()]);
        let s = self.operator("_$sST7CombineE9publisherAA10PublishersO8SequenceVy_xs5NeverOGvg", arr.at(), ty, &[arr_ty, 0]);
        (s, ty)
    }
}

#[test]
fn a_subject_delivers_values_then_one_completion() {
    for arch in BOTH {
        let (subject, ty) = arch.passthrough(int(), error());
        let holder = [subject];
        let (values, ends) = (new_log(), new_log());
        let (vf, vc) = recorder(&values, read_int);
        let (cf, cc) = recorder(&ends, |f| super::core::error_existential() != 0 && is_nil(super::core::error_existential(), f.arg(0)));
        let c = arch.call(SINK, holder.as_ptr() as u64, 0, &[cf, cc, vf, vc, ty, publisher_wt(ty)]).ints[0];
        arch.send(subject, 1);
        arch.send(subject, 2);
        arch.finish(subject, error());
        arch.finish(subject, error());
        arch.send(subject, 3);
        assert_eq!(ints(&values), [1, 2], "{arch:?}");
        assert_eq!(*lock(&ends), [true], "finished once");
        // A subscriber that comes late still hears the end.
        let late = new_log();
        let (lf, lc) = recorder(&late, |_| ());
        let c2 = arch.call(SINK, holder.as_ptr() as u64, 0, &[lf, lc, vf, vc, ty, publisher_wt(ty)]).ints[0];
        assert_eq!(lock(&late).len(), 1);
        for o in [c, c2, subject, vc, cc, lc] {
            release(o);
        }
    }
}

#[test]
fn cancelling_or_letting_go_ends_a_subscription() {
    for arch in BOTH {
        let (subject, ty) = arch.passthrough(int(), never());
        let holder = [subject];
        let (first, a) = arch.sink(ty, holder.as_ptr() as u64);
        let (second, b) = arch.sink(ty, holder.as_ptr() as u64);
        arch.send(subject, 1);
        arch.call(CANCEL, first, 0, &[]);
        arch.send(subject, 2);
        release(second);
        arch.send(subject, 3);
        assert_eq!((ints(&a), ints(&b)), (vec![1], vec![1, 2]), "{arch:?}");
        release(first);
        assert_eq!(swift_retainCount(subject as *const SwiftHeapObject), 1);
        release(subject);
    }
}

#[test]
fn a_current_value_subject_replays_its_value() {
    for arch in BOTH {
        let ty = type_of(CURRENT, &[int(), never(), error_table(never())]);
        let subject = arch.call(&format!("{CURRENT}yACyxq_GxcfC"), ty, 0, &[Slot::int(10).given()]).ints[0];
        let holder = [subject];
        let (c, log) = arch.sink(ty, holder.as_ptr() as u64);
        arch.call(&format!("{CURRENT}5valuexvs"), subject, 0, &[Slot::int(20).given()]);
        // `value += 5` through the modify accessor
        let mut buffer = [0u64; 4];
        let r = arch.call(&format!("{CURRENT}5valuexvM"), subject, 0, &[buffer.as_mut_ptr() as u64]).ints;
        wr64(r[1], rd64(r[1]) + 5);
        let resume: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(r[0]) };
        resume(buffer.as_mut_ptr() as u64, 0);
        let v = arch.operator(&format!("{CURRENT}5valuexvg"), subject, int(), &[]);
        assert_eq!((rd64(v.at()), ints(&log)), (25, vec![10, 20, 25]), "{arch:?}");
        release(c);
        release(subject);
    }
}

#[test]
fn values_are_owned_all_the_way_through_operators() {
    // Strings too long to be stored inline: every copy must count.
    for arch in BOTH {
        let (subject, subject_ty) = arch.passthrough(string(), never());
        let holder = [subject];
        let storage = alloc_object(crate::data_overlay::data_storage_class_meta() as u64, 64);
        let text = [5u64 | 0xd000_0000_0000_0000, storage];
        // map { $0 }, then eraseToAnyPublisher()
        let (f, ctx) = swift_closure(|f| init_copy(string(), f.indirect, f.arg(0)));
        let map_ty = metadata_for(&super::ops::MAP, &[subject_ty, string()]);
        let mapped = arch.operator(MAP, holder.as_ptr() as u64, map_ty, &[f, ctx, subject_ty, string(), publisher_wt(subject_ty)]);
        let any = [arch.call(ERASE, mapped.at(), 0xdead_0000, &[map_ty, publisher_wt(map_ty)]).ints[0]];
        let any_ty = metadata_for(&super::classes::ANY_PUBLISHER, &[string(), never()]);
        let seen = new_log();
        let (vf, vc) = recorder(&seen, |f| rd64(f.arg(0) + 8));
        let c = arch.call(SINK_VALUE, any.as_ptr() as u64, 0, &[vf, vc, any_ty, publisher_wt(any_ty)]).ints[0];
        for _ in 0..3 {
            arch.call(&format!("{PASSTHROUGH}4sendyyxF"), subject, 0, &[text.as_ptr() as u64]);
        }
        assert_eq!(*lock(&seen), [storage; 3]);
        assert_eq!(swift_retainCount(storage as *const _), 1, "{arch:?}: every copy was released");
        release(c);
        release(vc);
        destroy(any_ty, any.as_ptr() as u64);
        drop(mapped);
        assert_eq!(swift_retainCount(ctx as *const _), 1, "the operator let go of its closure");
        release(ctx);
        assert_eq!(swift_retainCount(subject as *const _), 1, "and of its upstream");
        release(subject);
        release(storage);
    }
}

#[test]
fn single_upstream_operators() {
    for arch in BOTH {
        let run = |values: &[i64], op: &dyn Fn(u64, u64) -> (Slot, u64)| {
            let (source, ty) = arch.sequence(values);
            let (p, ty) = op(source.at(), ty);
            let (c, log) = arch.sink(ty, p.at());
            release(c);
            ints(&log)
        };
        let predicate = |f: fn(i64) -> bool| swift_closure(move |x| x.ret1(f(read_int(x)) as u64));
        let one = |name: &'static str, spec: &'static Spec, head: Vec<u64>| {
            move |p: u64, ty: u64| {
                let mut args = head.clone();
                args.extend([ty, publisher_wt(ty)]);
                let result = metadata_for(spec, &[ty]);
                (arch.operator(name, p, result, &args), result)
            }
        };
        let (even, ec) = predicate(|v| v % 2 == 0);
        let filter = one("_$s7Combine9PublisherPAAE6filteryAA10PublishersO6FilterVy_xGSb6OutputQzcF", &super::ops::FILTER, vec![even, ec]);
        assert_eq!(run(&[1, 2, 3, 4], &filter), [2, 4], "{arch:?}");
        let (small, sc) = predicate(|v| v < 3);
        let drop_while = one("_$s7Combine9PublisherPAAE4drop5whileAA10PublishersO9DropWhileVy_xGSb6OutputQzc_tF", &super::ops::DROP_WHILE, vec![small, sc]);
        assert_eq!(run(&[1, 2, 3, 1], &drop_while), [3, 1]);
        let first = one("_$s7Combine9PublisherPAAE5first5whereAA10PublishersO10FirstWhereVy_xGSb6OutputQzc_tF", &super::ops::FIRST_WHERE, vec![even, ec]);
        assert_eq!(run(&[1, 3, 4, 6], &first), [4]);
        let drop_first = one("_$s7Combine9PublisherPAAE9dropFirstyAA10PublishersO4DropVy_xGSiF", &super::ops::DROP, vec![2]);
        assert_eq!(run(&[1, 2, 3, 4], &drop_first), [3, 4]);
        for (n, expect) in [(2, vec![1, 2]), (0, vec![])] {
            let prefix = one("_$s7Combine9PublisherPAAE6prefixyAA10PublishersO6OutputVy_xGSiF", &super::ops::OUTPUT, vec![n]);
            assert_eq!(run(&[1, 2, 3], &prefix), expect);
        }
        // removeDuplicates() where Output: Equatable
        let dedup = |p: u64, ty: u64| {
            let result = metadata_for(&super::ops::REMOVE_DUPLICATES, &[ty]);
            let args = [ty, publisher_wt(ty), sym("_$sSiSQsWP")];
            (arch.operator("_$s7Combine9PublisherPAASQ6OutputRpzrlE16removeDuplicatesAA10PublishersO06RemoveE0Vy_xGyF", p, result, &args), result)
        };
        assert_eq!(run(&[1, 1, 2, 2, 1], &dedup), [1, 2, 1]);
        // scan(100, +)
        let (sum, sum_c) = swift_closure(|f| wr64(f.indirect, rd64(f.arg(0)) + rd64(f.arg(1))));
        let scan = |p: u64, ty: u64| {
            let result = metadata_for(&super::ops::SCAN, &[ty, int()]);
            let initial = Slot::int(100);
            let args = [initial.at(), sum, sum_c, ty, int(), publisher_wt(ty)];
            (arch.operator("_$s7Combine9PublisherPAAE4scanyAA10PublishersO4ScanVy_xqd__Gqd___qd__qd___6OutputQztctlF", p, result, &args), result)
        };
        assert_eq!(run(&[1, 2, 3], &scan), [101, 103, 106]);
        // compactMap { $0 % 2 == 0 ? $0 * 10 : nil }
        let (cm, cm_c) = swift_closure(|f| {
            let v = read_int(f);
            wr64(f.indirect, v as u64 * 10);
            store_nil(int(), f.indirect, v % 2 != 0);
        });
        let compact = |p: u64, ty: u64| {
            let result = metadata_for(&super::ops::COMPACT_MAP, &[ty, int()]);
            let args = [cm, cm_c, ty, int(), publisher_wt(ty)];
            (arch.operator("_$s7Combine9PublisherPAAE10compactMapyAA10PublishersO07CompactD0Vy_xqd__Gqd__Sg6OutputQzclF", p, result, &args), result)
        };
        assert_eq!(run(&[1, 2, 3, 4], &compact), [20, 40]);
        // prepend(9, 8): arg0 = the array of a variadic call
        let prepend = |p: u64, ty: u64| {
            let arr = super::sources::array_from(int(), &[Slot::int(9).0, Slot::int(8).0]);
            let seq = metadata_for(&super::sources::SEQUENCE, &[array_of(int()), never()]);
            let result = metadata_for(&super::multi::CONCATENATE, &[seq, ty]);
            let name = "_$s7Combine9PublisherPAAE7prependyAA10PublishersO11ConcatenateVy_AF8SequenceVy_Say6OutputQzG7FailureQzGxGALd_tF";
            let s = arch.operator(name, p, result, &[arr, ty, publisher_wt(ty)]);
            release(arr);
            (s, result)
        };
        assert_eq!(run(&[1, 2], &prepend), [9, 8, 1, 2]);
    }
}

#[test]
fn map_through_a_key_path_takes_its_type_from_the_path() {
    let pair = tuple(&[int(), int()]);
    let kp = keypath::swift_getKeyPath(keypath::tests::pattern("Si_Sit", "Si", &[Ok(1 << 24 | 0x80_0000 | 8)]), std::ptr::null()) as u64;
    for arch in BOTH {
        let (subject, ty) = arch.passthrough(pair, never());
        let holder = [subject];
        let result = metadata_for(&super::ops::MAP_KEYPATH, &[ty, int()]);
        let name = "_$s7Combine9PublisherPAAE3mapyAA10PublishersO10MapKeyPathVy_xqd__Gs0fG0Cy6OutputQzqd__GlF";
        let p = arch.operator(name, holder.as_ptr() as u64, result, &[kp, ty, publisher_wt(ty)]);
        let (c, log) = arch.sink(result, p.at());
        let v = [3u64, 4];
        arch.call(&format!("{PASSTHROUGH}4sendyyxF"), subject, 0, &[v.as_ptr() as u64]);
        assert_eq!(ints(&log), [4], "{arch:?}");
        release(c);
        release(subject);
    }
}

#[test]
fn operators_with_several_upstreams() {
    for arch in BOTH {
        let (a, ty) = arch.passthrough(int(), never());
        let (b, _) = arch.passthrough(int(), never());
        let (ha, hb) = ([a], [b]);
        let (pa, pb) = (ha.as_ptr() as u64, hb.as_ptr() as u64);
        let wt = publisher_wt(ty);
        let two = |name: &str, spec: &'static Spec| {
            let result = metadata_for(spec, &[ty, ty]);
            (arch.operator(name, pa, result, &[pb, ty, ty, wt, wt]), result)
        };
        let (merge, merge_ty) = two(
            "_$s7Combine9PublisherPAAE5merge4withAA10PublishersO5MergeVy_xqd__Gqd___tAaBRd__7FailureQyd__AKRtz6OutputQyd__ANRtzlF",
            &super::multi::MERGE,
        );
        let (latest, latest_ty) =
            two("_$s7Combine9PublisherPAAE13combineLatestyAA10PublishersO0aD0Vy_xqd__Gqd__AaBRd__7FailureQyd__AJRtzlF", &super::multi::LATEST);
        let (zip, zip_ty) = two("_$s7Combine9PublisherPAAE3zipyAA10PublishersO3ZipVy_xqd__Gqd__AaBRd__7FailureQyd__AJRtzlF", &super::multi::ZIP);
        let (c1, merged) = arch.sink(merge_ty, merge.at());
        let pairs = |ty: u64, p: u64| {
            let log = new_log();
            let (f, ctx) = recorder(&log, |f| (rd64(f.arg(0)), rd64(f.arg(0) + 8)));
            let c = arch.call(SINK_VALUE, p, 0, &[f, ctx, ty, publisher_wt(ty)]).ints[0];
            release(ctx);
            (c, log)
        };
        let (c2, combined) = pairs(latest_ty, latest.at());
        let (c3, zipped) = pairs(zip_ty, zip.at());
        for (s, v) in [(a, 1), (a, 2), (b, 10), (b, 20), (a, 3)] {
            arch.send(s, v);
        }
        assert_eq!(ints(&merged), [1, 2, 10, 20, 3], "{arch:?}");
        assert_eq!(*lock(&combined), [(2, 10), (2, 20), (3, 20)]);
        assert_eq!(*lock(&zipped), [(1, 10), (2, 20)]);
        for o in [c1, c2, c3, a, b] {
            release(o);
        }
    }
}

#[test]
fn inner_publishers_and_their_types() {
    for arch in BOTH {
        // flatMap { [$0, $0 * 10].publisher }: T and the inner type are both passed
        let (source, ty) = arch.sequence(&[1, 2]);
        let (_, inner) = arch.sequence(&[]);
        let (f, ctx) = swift_closure(move |x| {
            let v = read_int(x);
            let (p, ty) = Arch::Intel.sequence(&[v, v * 10]);
            init_copy(ty, x.indirect, p.at());
        });
        let result = metadata_for(&super::multi::FLAT_MAP, &[inner, ty]);
        let (swt, iwt) = (publisher_wt(ty), publisher_wt(inner));
        let general = "_$s7Combine9PublisherPAAE7flatMap13maxPublishers_AA0F0O04FlatD0Vy_qd_0_xGAA11SubscribersO6DemandV_qd_0_6OutputQzctAOQyd_0_Rsd__AaBRd_0_7FailureQyd_0_ARRtzr0_lF";
        let p = arch.operator(general, source.at(), result, &[UNLIMITED, f, ctx, ty, int(), inner, swt, iwt]);
        let (c, log) = arch.sink(result, p.at());
        assert_eq!(ints(&log), [1, 10, 2, 20], "{arch:?}");
        release(c);
        let never_fails = "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE7flatMap13maxPublishers_AA0H0O04FlatF0Vy_qd__xGAA11SubscribersO6DemandV_qd__6OutputQzctAaBRd__AeFRtd__lF";
        let p = arch.operator(never_fails, source.at(), result, &[1, f, ctx, ty, inner, swt, iwt]);
        let (c, log) = arch.sink(result, p.at());
        assert_eq!(ints(&log), [1, 10, 2, 20], "one at a time");
        release(c);

        // switchToLatest: a subject of subjects
        let (inner_a, inner_ty) = arch.passthrough(int(), never());
        let (inner_b, _) = arch.passthrough(int(), never());
        let (outer, outer_ty) = arch.passthrough(inner_ty, never());
        let holder = [outer];
        let switch_ty = metadata_for(&super::multi::SWITCH_TO_LATEST, &[inner_ty, outer_ty]);
        let name = "_$s7Combine9PublisherPAAs5NeverO7FailureRtzAaB6OutputRpzAeH_AFRTzrlE14switchToLatestAA10PublishersO06SwitchgH0Vy_AIxGyF";
        let p = arch.operator(name, holder.as_ptr() as u64, switch_ty, &[outer_ty, publisher_wt(outer_ty), publisher_wt(inner_ty)]);
        let (c, log) = arch.sink(switch_ty, p.at());
        for s in [inner_a, inner_b] {
            let v = [s];
            arch.call(&format!("{PASSTHROUGH}4sendyyxF"), outer, 0, &[v.as_ptr() as u64]);
            arch.send(inner_a, 1);
            arch.send(inner_b, 2);
        }
        assert_eq!(ints(&log), [1, 2], "only the latest inner publisher counts");
        for o in [c, inner_a, inner_b, outer, ctx] {
            release(o);
        }
    }
}

#[test]
fn a_failure_can_be_caught_and_a_buffer_keeps_what_was_not_asked_for() {
    for arch in BOTH {
        let (subject, ty) = arch.passthrough(int(), error());
        let holder = [subject];
        let (_, fallback) = arch.sequence(&[]);
        let (f, ctx) = swift_closure(|x| {
            let (p, ty) = Arch::Intel.sequence(&[7, 8]);
            init_copy(ty, x.indirect, p.at());
        });
        let result = metadata_for(&super::multi::CATCH, &[ty, fallback]);
        let name = "_$s7Combine9PublisherPAAE5catchyAA10PublishersO5CatchVy_xqd__Gqd__7FailureQzcAaBRd__6OutputQyd__ALRtzlF";
        let p = arch.operator(name, holder.as_ptr() as u64, result, &[f, ctx, ty, fallback, publisher_wt(ty), publisher_wt(fallback)]);
        let (c, log) = arch.sink(result, p.at());
        arch.send(subject, 1);
        let err = stdlib::swift_allocError(int() as *const c_void, std::ptr::null(), std::ptr::null_mut(), false).object as u64;
        let failure = super::core::Completion::Failure(super::core::failure_from_error(err));
        let swift = super::core::completion_to_swift(&failure, error());
        arch.call(&format!("{PASSTHROUGH}4send10completionyAA11SubscribersO10CompletionOy_q_G_tF"), subject, 0, &[swift.p()]);
        assert_eq!(ints(&log), [1, 7, 8], "{arch:?}");
        drop((swift, failure));
        release(c);
        release(ctx);
        release(subject);

        // buffer(size: 2, prefetch: .byRequest, whenFull: .dropOldest)
        let (subject, ty) = arch.passthrough(int(), never());
        let holder = [subject];
        let strategy_ty = type_of("_$s7Combine10PublishersO17BufferingStrategyO", &[never()]);
        let case = rd32(sym("_$s7Combine10PublishersO17BufferingStrategyO10dropOldestyAEy_xGAGms5ErrorRzlFWC"));
        let strategy = Slot::uninit(strategy_ty, |p| enum_inject(strategy_ty, p, case));
        let prefetch = 1u8;
        let result = metadata_for(&super::multi::BUFFER, &[ty]);
        let name = "_$s7Combine9PublisherPAAE6buffer4size8prefetch8whenFullAA10PublishersO6BufferVy_xGSi_AI16PrefetchStrategyOAI09BufferingK0Oy_7FailureQzGtF";
        let args = [2, &prefetch as *const u8 as u64, strategy.at(), ty, publisher_wt(ty)];
        let p = arch.operator(name, holder.as_ptr() as u64, result, &args);
        let app = AppSubscriber::attach(result, p.at(), 0);
        for v in 1..=4 {
            arch.send(subject, v);
        }
        arch.finish(subject, never());
        assert!(app.values().is_empty(), "nothing was asked for");
        app.request(1);
        assert_eq!((app.values(), app.finished()), (vec![3], false));
        app.request(5);
        assert_eq!((app.values(), app.finished()), (vec![3, 4], true), "kept after the upstream ended");
        release(subject);
    }
}

// ---------------------------------------------------------------- an app's own subscriber

/// State of a Swift subscriber implemented by "the app": it asks for one more value from
/// inside `receive` for each it gets, `extra` times.
#[derive(Default)]
struct AppState {
    values: Vec<i64>,
    finished: bool,
    subscription: Option<super::core::Val>,
    extra: usize,
}
struct AppSubscriber(u64);
fn app_state(p: u64) -> &'static Mutex<AppState> {
    app_class().get(rd64(p)).unwrap()
}
fn app_class() -> &'static BoxClass<Mutex<AppState>> {
    static C: OnceLock<BoxClass<Mutex<AppState>>> = OnceLock::new();
    C.get_or_init(|| {
        let c = BoxClass::new("AppSubscriber");
        let d = descriptor_of(c.md);
        conformance::define(d, proto_subscriber(), None, |ty| {
            vec![
                (slot(SUB_BASE_ID), identity_table(descriptor_of(ty), ty)),
                (slot(SUB_INPUT), int()),
                (slot(SUB_FAILURE), never()),
                (slot(SUB_RECEIVE_SUBSCRIPTION), crate::swift_entry_addr!(obuntu_aot_test_app_subscription) as u64),
                (slot(SUB_RECEIVE), crate::swift_entry_addr!(obuntu_aot_test_app_value) as u64),
                (slot(SUB_RECEIVE_COMPLETION), crate::swift_entry_addr!(obuntu_aot_test_app_completion) as u64),
            ]
        });
        c
    })
}
fn request(subscription: &super::core::Val, n: u64) {
    let (v, ty, wt) = open_existential(subscription.p());
    // Through the dispatch thunk, as code outside Combine does.
    call(sym("_$s7Combine12SubscriptionP7requestyyAA11SubscribersO6DemandVFTj"), v, 0, &[n, ty, wt]);
}
extern "C" fn app_subscription(f: &mut SwiftFrame) {
    let s = super::core::Val::copy(existential_of(proto_subscription()), f.arg(0));
    lock(app_state(f.self_)).subscription = Some(s);
}
crate::swift_entry!(obuntu_aot_test_app_subscription, app_subscription);
extern "C" fn app_value(f: &mut SwiftFrame) {
    let again = {
        let mut s = lock(app_state(f.self_));
        s.values.push(rd64(f.arg(0)) as i64);
        let again = s.extra > 0;
        s.extra = s.extra.saturating_sub(1);
        again.then(|| s.subscription.clone()).flatten()
    };
    if let Some(s) = again {
        request(&s, 1);
    }
    f.ret1(0);
}
crate::swift_entry!(obuntu_aot_test_app_value, app_value);
extern "C" fn app_completion(f: &mut SwiftFrame) {
    lock(app_state(f.self_)).finished = true;
}
crate::swift_entry!(obuntu_aot_test_app_completion, app_completion);

impl AppSubscriber {
    /// Subscribes to the publisher at `p` through `Publisher.receive(subscriber:)`.
    fn attach(ty: u64, p: u64, extra: usize) -> AppSubscriber {
        let s = AppSubscriber(app_class().make(Mutex::new(AppState { extra, ..Default::default() })));
        let holder = [s.0];
        let (md, wt) = (app_class().md, conforms(app_class().md, proto_subscriber()));
        let thunk = sym("_$s7Combine9PublisherP7receive10subscriberyqd___tAA10SubscriberRd__7FailureQyd__AGRtz5InputQyd__6OutputRtzlFTj");
        call(thunk, p, 0, &[holder.as_ptr() as u64, md, wt, ty, publisher_wt(ty)]);
        s
    }
    fn state(&self) -> &'static Mutex<AppState> {
        app_class().get(self.0).unwrap()
    }
    fn request(&self, n: u64) {
        let s = lock(self.state()).subscription.clone().unwrap();
        request(&s, n);
    }
    fn values(&self) -> Vec<i64> {
        lock(self.state()).values.clone()
    }
    fn finished(&self) -> bool {
        lock(self.state()).finished
    }
}

#[test]
fn an_app_subscriber_gets_only_what_it_asks_for_and_may_ask_while_receiving() {
    let (source, ty) = Arch::Intel.sequence(&[1, 2, 3, 4, 5]);
    let app = AppSubscriber::attach(ty, source.at(), 2);
    assert!(app.values().is_empty());
    app.request(1);
    assert_eq!(app.values(), [1, 2, 3], "one asked for, and two more from inside receive(_:)");
    app.request(UNLIMITED);
    assert_eq!((app.values(), app.finished()), (vec![1, 2, 3, 4, 5], true));
}

#[test]
fn an_app_publisher_is_driven_through_its_witness() {
    // struct Constant: Publisher { value }: sends its value twice, then finishes.
    static CONSTANT: OnceLock<u64> = OnceLock::new();
    let ty = *CONSTANT.get_or_init(|| {
        let d = gtype::plain_descriptor(module(), "Constant", false);
        conformance::define(d, proto_publisher(), None, |_| {
            let mut w = publisher_witnesses(int(), never());
            w.push((slot(PUB_RECEIVE), crate::swift_entry_addr!(obuntu_aot_test_app_publisher) as u64));
            w
        });
        crate::tuple_meta::host_struct_metadata(d as *const c_void, &[], &[int() as usize]) as u64
    });
    for arch in BOTH {
        let value = Slot::int(6);
        let (f, ctx) = swift_closure(|f| wr64(f.indirect, rd64(f.arg(0)) + 1));
        let map_ty = metadata_for(&super::ops::MAP, &[ty, int()]);
        let p = arch.operator(MAP, value.at(), map_ty, &[f, ctx, ty, int(), publisher_wt(ty)]);
        let (c, log) = arch.sink(map_ty, p.at());
        assert_eq!(ints(&log), [7, 7], "{arch:?}");
        release(c);
        release(ctx);
    }
}

extern "C" fn receive(f: &mut SwiftFrame) {
    let (value, sub, ty, wt) = (rd64(f.self_), f.arg(0), f.arg(1), f.arg(2));
    let subscription = subscription_existential(super::core::done());
    call(witness(wt, SUB_RECEIVE_SUBSCRIPTION), sub, 0, &[subscription.p(), ty, wt]);
    for _ in 0..2 {
        let demand = call(witness(wt, SUB_RECEIVE), sub, 0, &[&value as *const u64 as u64, ty, wt]).ints[0];
        assert_eq!(demand, 0);
    }
    let c = super::core::completion_to_swift(&super::core::Completion::Finished, never());
    call(witness(wt, SUB_RECEIVE_COMPLETION), sub, 0, &[c.p(), ty, wt]);
}
crate::swift_entry!(obuntu_aot_test_app_publisher, receive);

static NOW: Mutex<u64> = Mutex::new(1000);
static ASKED: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

extern "C" fn now(f: &mut SwiftFrame) {
    wr64(f.indirect, *lock(&NOW));
}
crate::swift_entry!(obuntu_aot_test_sched_now, now);

extern "C" fn tolerance(f: &mut SwiftFrame) {
    wr64(f.indirect, 7);
}
crate::swift_entry!(obuntu_aot_test_sched_tolerance, tolerance);

extern "C" fn run_after(f: &mut SwiftFrame) {
    assert!(is_nil(known_type("Sb"), f.arg(2)), "no options");
    lock(&ASKED).push((rd64(f.arg(0)), rd64(f.arg(1))));
    *lock(&NOW) = rd64(f.arg(0));
    call(f.arg(3), f.arg(4), 0, &[]);
}
crate::swift_entry!(obuntu_aot_test_sched_after, run_after);

// ---------------------------------------------------------------- @Published

/// `class Model: ObservableObject { let id: Int; var name: String; @Published var count: Int;
/// var tail: Int }`, with the field descriptors the compiler writes.
struct Model {
    ty: u64,
    /// Key path to `_count`.
    storage: u64,
    wrapped: u64,
}
const COUNT_OFFSET: u64 = 40;
fn model() -> &'static Model {
    static M: OnceLock<Model> = OnceLock::new();
    M.get_or_init(|| {
        let _ = symbols();
        let d = gtype::plain_descriptor(module(), "Model", false);
        // A class descriptor with four fields, whose offsets start at metadata word 10.
        let class = arena::alloc(64, 8);
        wr32(class, 16 | 0x40);
        arena::set_rel(class + 4, module());
        arena::set_rel(class + 8, d + 8 + rd32(d + 8) as u64);
        wr32(class + 36, 4);
        wr32(class + 40, 10);
        let fields = arena::alloc(16 + 4 * 12, 4);
        arena::set_rel(class + 16, fields);
        wr32(fields + 8, 1 | 12 << 16);
        wr32(fields + 12, 4);
        for (i, ty) in ["Si", "SS", "7Combine9PublishedVySiG", "Si"].iter().enumerate() {
            arena::set_rel(fields + 16 + 12 * i as u64 + 4, arena::cstr(ty));
        }
        let md = crate::generic_class::allocate(class as usize, std::ptr::null(), 0, 0, 4) as u64;
        for (i, offset) in [16, 24, COUNT_OFFSET, 48].into_iter().enumerate() {
            wr64(md + 80 + 8 * i as u64, offset);
        }
        crate::metadata::register_mangled_type("4Test5ModelC", md as *const c_void);
        let class_var = |at: u64| Ok(3 << 24 | 0x80_0000 | at as u32);
        let path = |value: &str, at: u64| {
            keypath::swift_getKeyPath(keypath::tests::pattern("4Test5ModelC", value, &[class_var(at)]), std::ptr::null()) as u64
        };
        Model { ty: md, storage: path("7Combine9PublishedVySiG", COUNT_OFFSET), wrapped: path("Si", COUNT_OFFSET) }
    })
}
macro_rules! published_subscript {
    ($suffix:literal) => {
        concat!("_$s7Combine9PublishedV18_enclosingInstance7wrapped7storagexqd___s24ReferenceWritableKeyPathCyqd__xGAHyqd__ACyxGGtcRld__Clui", $suffix, "Z")
    };
}
const WILL_CHANGE: &str = "_$s7Combine16ObservableObjectPA2A0bC9PublisherC0c10WillChangeD0RtzrlE06objecteF0AEvg";

impl Arch {
    fn new_model(self, count: i64) -> u64 {
        let object = alloc_object(model().ty, 64);
        for (at, v) in [(16, 0x1111), (24, 0x2222), (32, 0xe000_0000_0000_0000), (48, 0x4444)] {
            wr64(object + at, v);
        }
        self.call("_$s7Combine9PublishedV12initialValueACyxGx_tcfC", 0, object + COUNT_OFFSET, &[Slot::int(count).given(), int()]);
        object
    }
    fn set_count(self, object: u64, v: i64) {
        self.call(published_subscript!("s"), 0, 0, &[Slot::int(v).given(), object, model().wrapped, model().storage]);
    }
    fn count(self, object: u64) -> i64 {
        let v = self.operator(published_subscript!("g"), 0, int(), &[object, model().wrapped, model().storage]);
        rd64(v.at()) as i64
    }
}

#[test]
fn a_published_property_among_other_fields() {
    for arch in BOTH {
        let object = arch.new_model(1);
        assert_eq!(arch.count(object), 1);
        arch.set_count(object, 2);
        let mut buffer = [0u64; 4];
        let args = [buffer.as_mut_ptr() as u64, object, model().wrapped, model().storage];
        let r = arch.call(published_subscript!("M"), 0, 0, &args).ints;
        wr64(r[1], rd64(r[1]) * 21);
        let resume: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(r[0]) };
        resume(buffer.as_mut_ptr() as u64, 0);
        assert_eq!(arch.count(object), 42, "{arch:?}");
        let others = [16, 24, 32, 48].map(|at| rd64(object + at));
        assert_eq!(others, [0x1111, 0x2222, 0xe000_0000_0000_0000, 0x4444], "the fields around it are untouched");
        release(object);
    }
}

#[test]
fn changing_a_published_property_tells_the_object_first_and_stores_last() {
    for arch in BOTH {
        let object = arch.new_model(1);
        let will_change = arch.call(WILL_CHANGE, object, 0, &[model().ty, 0]).ints[0];
        assert_eq!(arch.call(WILL_CHANGE, object, 0, &[model().ty, 0]).ints[0], will_change, "one publisher per object");
        let publisher_ty = sym("_$s7Combine25ObservableObjectPublisherCN");
        let events = new_log::<String>();
        let holder = [will_change];
        let (e1, e2) = (events.clone(), events.clone());
        let (wf, wc) = swift_closure(move |_| lock(&e1).push(format!("will change from {}", arch.count(object))));
        let c1 = arch.call(SINK_VALUE, holder.as_ptr() as u64, 0, &[wf, wc, publisher_ty, publisher_wt(publisher_ty)]).ints[0];
        // $count
        let published = metadata_for(&super::published::PUBLISHED, &[int()]);
        let projected_ty = metadata_for(&super::published::PUBLISHED_PUBLISHER, &[int()]);
        let projected = arch.operator("_$s7Combine9PublishedV14projectedValueAC9PublisherVyx_Gvg", object + COUNT_OFFSET, projected_ty, &[published]);
        let (vf, vc) = swift_closure(move |f| lock(&e2).push(format!("{} while {}", read_int(f), arch.count(object))));
        let c2 = arch.call(SINK_VALUE, projected.at(), 0, &[vf, vc, projected_ty, publisher_wt(projected_ty)]).ints[0];
        arch.set_count(object, 5);
        assert_eq!(*lock(&events), ["1 while 1", "will change from 1", "5 while 1"], "{arch:?}");
        arch.call("_$s7Combine25ObservableObjectPublisherC4sendyyF", will_change, 0, &[]);
        assert_eq!(lock(&events).pop().as_deref(), Some("will change from 5"), "sent by hand");
        assert_eq!(arch.count(object), 5);

        // assign(to: &$count) and assign(to: \.tail, on: object)
        let (subject, ty) = arch.passthrough(int(), never());
        let source = [subject];
        let assign = "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2toyAA9PublishedVABVy6OutputQz_Gz_tF";
        arch.call(assign, source.as_ptr() as u64, 0, &[projected.at(), ty, publisher_wt(ty)]);
        let tail = keypath::swift_getKeyPath(keypath::tests::pattern("4Test5ModelC", "Si", &[Ok(3 << 24 | 0x80_0000 | 48)]), std::ptr::null()) as u64;
        let assign_on = "_$s7Combine9PublisherPAAs5NeverO7FailureRtzrlE6assign2to2onAA14AnyCancellableCs24ReferenceWritableKeyPathCyqd__6OutputQzG_qd__tlF";
        let root = [object];
        let c3 = arch.call(assign_on, source.as_ptr() as u64, 0, &[tail, root.as_ptr() as u64, ty, publisher_wt(ty)]).ints[0];
        arch.send(subject, 77);
        assert_eq!((arch.count(object), rd64(object + 48)), (77, 77));
        assert_eq!(rd64(object + 24), 0x2222);
        for o in [c1, c2, c3, wc, vc, subject, will_change, will_change, object] {
            release(o);
        }
    }
}

// ---------------------------------------------------------------- sharing, futures, storage

#[test]
fn a_shared_upstream_runs_while_anyone_listens() {
    for arch in BOTH {
        let (subject, ty) = arch.passthrough(int(), never());
        let holder = [subject];
        // handleEvents counts subscriptions and cancellations of what is shared.
        let events = new_log();
        let (sf, sc) = recorder(&events, |_| 's');
        let (kf, kc) = recorder(&events, |_| 'c');
        let handled_ty = metadata_for(&super::ops::HANDLE_EVENTS, &[ty]);
        let name = "_$s7Combine9PublisherPAAE12handleEvents19receiveSubscription0E6Output0E10Completion0E6Cancel0E7RequestAA10PublishersO06HandleD0Vy_xGyAA0F0_pcSg_y0G0QzcSgyAA11SubscribersO0H0Oy_7FailureQzGcSgyycSgyAU6DemandVcSgtF";
        let args = [sf, sc, 0, 0, 0, 0, kf, kc, 0, 0, ty, publisher_wt(ty)];
        let handled = arch.operator(name, holder.as_ptr() as u64, handled_ty, &args);
        let shared = [arch.call("_$s7Combine9PublisherPAAE5shareAA10PublishersO5ShareCy_xGyF", handled.at(), 0, &[handled_ty, publisher_wt(handled_ty)]).ints[0]];
        let shared_ty = rd64(shared[0]);
        let (a, log_a) = arch.sink(shared_ty, shared.as_ptr() as u64);
        let (b, log_b) = arch.sink(shared_ty, shared.as_ptr() as u64);
        arch.send(subject, 1);
        release(a);
        arch.send(subject, 2);
        assert_eq!((ints(&log_a), ints(&log_b)), (vec![1], vec![1, 2]), "{arch:?}");
        assert_eq!(*lock(&events), ['s']);
        release(b);
        assert_eq!(*lock(&events), ['s', 'c'], "the last one out cancels the upstream");
        let (c, log_c) = arch.sink(shared_ty, shared.as_ptr() as u64);
        arch.send(subject, 3);
        assert_eq!((ints(&log_c), lock(&events).len()), (vec![3], 3), "and the next one starts it again");
        for o in [c, shared[0], subject, sc, kc] {
            release(o);
        }
    }
}

#[test]
fn multicast_connects_once_and_autoconnect_follows_its_subscribers() {
    for arch in BOTH {
        let (source, ty) = arch.passthrough(int(), never());
        let (relay, _) = arch.passthrough(int(), never());
        let holder = [source];
        let name = "_$s7Combine9PublisherPAAE9multicast7subjectAA10PublishersO9MulticastCy_xqd__Gqd___tAA7SubjectRd__7FailureQyd__ALRtz6OutputQyd__AORtzlF";
        // The subject is passed as the object it is.
        let multicast = [arch.call(name, holder.as_ptr() as u64, 0, &[relay, ty, ty, publisher_wt(ty), conforms(ty, proto("Subject"))]).ints[0]];
        let multicast_ty = rd64(multicast[0]);
        let auto = "_$s7Combine20ConnectablePublisherPAAE11autoconnectAA10PublishersO11AutoconnectCy_xGyF";
        let auto = [arch.call(auto, multicast.as_ptr() as u64, 0, &[multicast_ty, conforms(multicast_ty, proto("ConnectablePublisher"))]).ints[0]];
        let auto_ty = rd64(auto[0]);
        arch.send(source, 1);
        let (a, log_a) = arch.sink(auto_ty, auto.as_ptr() as u64);
        let (b, log_b) = arch.sink(auto_ty, auto.as_ptr() as u64);
        arch.send(source, 2);
        release(a);
        arch.send(source, 3);
        release(b);
        arch.send(source, 4);
        let (c, log_c) = arch.sink(auto_ty, auto.as_ptr() as u64);
        arch.send(source, 5);
        assert_eq!((ints(&log_a), ints(&log_b), ints(&log_c)), (vec![2], vec![2, 3], vec![5]), "{arch:?}");
        for o in [c, auto[0], multicast[0], relay, source] {
            release(o);
        }
    }
}

#[test]
fn a_future_keeps_its_result() {
    for arch in BOTH {
        let ty = type_of("_$s7Combine6FutureC", &[int(), never(), error_table(never())]);
        let promise: Arc<Mutex<Option<super::core::Closure>>> = Arc::new(Mutex::new(None));
        let kept = promise.clone();
        let (f, ctx) = swift_closure(move |f| *lock(&kept) = Some(super::core::Closure::borrowed(f.arg(0), f.arg(1))));
        let future = [arch.call("_$s7Combine6FutureCyACyxq_Gyys6ResultOyxq_GcccfC", ty, 0, &[f, ctx]).ints[0]];
        let (a, log_a) = arch.sink(ty, future.as_ptr() as u64);
        let result_ty = result_of(int(), never());
        for v in [8, 9] {
            let r = Slot::uninit(result_ty, |p| {
                wr64(p, v);
                enum_inject(result_ty, p, 0);
            });
            let promise = lock(&promise).clone().unwrap();
            promise.call(&[r.at()], 0).unwrap();
        }
        let (b, log_b) = arch.sink(ty, future.as_ptr() as u64);
        assert_eq!((ints(&log_a), ints(&log_b)), (vec![8], vec![8]), "{arch:?}: fulfilled once, for everyone");
        for o in [a, b, future[0]] {
            release(o);
        }
    }
}

#[test]
fn cancellables_live_in_sets_and_arrays() {
    for arch in BOTH {
        let (subject, ty) = arch.passthrough(int(), never());
        let holder = [subject];
        let mut set = stdlib::empty_set_singleton_ptr() as u64;
        let mut array = stdlib::empty_array_storage_ptr() as u64;
        let mut all = Vec::new();
        for i in 0..20 {
            let (c, log) = arch.sink(ty, holder.as_ptr() as u64);
            if i % 2 == 0 {
                let store = "_$s7Combine14AnyCancellableC5store2inyShyACGz_tF";
                arch.call(store, c, 0, &[&mut set as *mut u64 as u64]);
                arch.call(store, c, 0, &[&mut set as *mut u64 as u64]);
            } else {
                let array_ty = array_of(rd64(c));
                let store = "_$s7Combine14AnyCancellableC5store2inyxz_tSmRzAC7ElementRtzlF";
                arch.call(store, c, 0, &[&mut array as *mut u64 as u64, array_ty, 0]);
            }
            release(c);
            all.push((c, log));
        }
        arch.send(subject, 4);
        assert!(all.iter().all(|(_, log)| ints(log) == [4]), "{arch:?}: kept alive by the collections");
        let stored = crate::hash_table::set_elements(&set as *const u64 as u64, rd64(all[0].0));
        assert_eq!(stored.len(), 10, "each once");
        let mut found: Vec<u64> = stored.iter().map(|&p| rd64(p)).collect();
        let mut expected: Vec<u64> = all.iter().step_by(2).map(|a| a.0).collect();
        found.sort();
        expected.sort();
        assert_eq!(found, expected);
        assert_eq!(rd64(array + 16), 10);
        for (c, _) in all {
            arch.call(CANCEL, c, 0, &[]);
            assert_eq!(swift_retainCount(c as *const _), 1);
        }
        assert_eq!(swift_retainCount(subject as *const _), 1);
    }
}

// ---------------------------------------------------------------- time

fn eventually(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}
/// A serial dispatch queue and its Swift type.
fn queue() -> (u64, u64) {
    let _ = symbols();
    let class = obuntu_abi_objc::runtime::objc_getClass(c"OS_dispatch_queue".as_ptr());
    let ty = crate::metadata::swift_getObjCClassMetadata(class as *const c_void) as u64;
    (obuntu_abi_darwin::sync::dispatch_queue_create(c"combine.test".as_ptr(), std::ptr::null()) as u64, ty)
}
const STRIDE: &str = "_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV6StrideV";
fn milliseconds(arch: Arch, n: i64) -> Slot {
    arch.operator(&format!("{STRIDE}12millisecondsyAGSiFZ"), 0, type_of(STRIDE, &[]), &[n as u64])
}

#[test]
fn strides_and_scheduler_times() {
    for arch in BOTH {
        assert_eq!(rd64(milliseconds(arch, 3).at()), 3_000_000);
        let literal = arch.operator(&format!("{STRIDE}14integerLiteralAGSi_tcfC"), 0, type_of(STRIDE, &[]), &[2]);
        assert_eq!(rd64(literal.at()), 2_000_000_000, "a literal is seconds");
        let run_loop = "_$sSo9NSRunLoopC10FoundationE17SchedulerTimeTypeV6StrideV";
        let v = arch.operator(&format!("{run_loop}12millisecondsyAGSiFZ"), 0, type_of(run_loop, &[]), &[250]);
        assert_eq!(f64::from_bits(rd64(v.at())), 0.25);
        let v = Slot::uninit(type_of(run_loop, &[]), |out| {
            arch.call_fp(&format!("{run_loop}7secondsyAGSdFZ"), 0, out, &[], &[1.5]);
        });
        assert_eq!(f64::from_bits(rd64(v.at())), 1.5);
    }
}

#[test]
fn receive_on_a_queue_keeps_the_order_and_leaves_the_sender() {
    for arch in BOTH {
        let (q, q_ty) = queue();
        let holder = [q];
        let (subject, ty) = arch.passthrough(int(), never());
        let source = [subject];
        let result = metadata_for(&super::time::RECEIVE_ON, &[ty, q_ty]);
        let name = "_$s7Combine9PublisherPAAE7receive2on7optionsAA10PublishersO9ReceiveOnVy_xqd__Gqd___16SchedulerOptionsQyd__SgtAA0I0Rd__lF";
        let p = arch.operator(name, source.as_ptr() as u64, result, &[holder.as_ptr() as u64, 0, ty, q_ty, publisher_wt(ty), conforms(q_ty, proto_scheduler())]);
        let threads = new_log();
        let log = new_log();
        let (l, t) = (log.clone(), threads.clone());
        let (f, ctx) = swift_closure(move |f| {
            lock(&t).push(std::thread::current().id());
            lock(&l).push(read_int(f));
        });
        let c = arch.call(SINK_VALUE, p.at(), 0, &[f, ctx, result, publisher_wt(result)]).ints[0];
        for v in 0..50 {
            arch.send(subject, v);
        }
        eventually("values on the queue", || lock(&log).len() == 50);
        assert_eq!(ints(&log), (0..50).collect::<Vec<_>>(), "{arch:?}");
        assert!(lock(&threads).iter().all(|&t| t != std::thread::current().id()));
        release(c);
        release(subject);
    }
}

#[test]
fn debounce_throttle_and_delay_follow_the_clock() {
    let arch = Arch::Arm;
    let (q, q_ty) = queue();
    let holder = [q];
    let (subject, ty) = arch.passthrough(int(), never());
    let source = [subject];
    let (wt, sched_wt) = (publisher_wt(ty), conforms(q_ty, proto_scheduler()));
    let (p, h) = (source.as_ptr() as u64, holder.as_ptr() as u64);
    let interval = milliseconds(arch, 300);
    let debounce_ty = metadata_for(&super::time::DEBOUNCE, &[ty, q_ty]);
    let name = "_$s7Combine9PublisherPAAE8debounce3for9scheduler7optionsAA10PublishersO8DebounceVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0I7OptionsQyd__SgtAA0I0Rd__lF";
    let debounced = arch.operator(name, p, debounce_ty, &[interval.at(), h, 0, ty, q_ty, wt, sched_wt]);
    let throttle_ty = metadata_for(&super::time::THROTTLE, &[ty, q_ty]);
    let name = "_$s7Combine9PublisherPAAE8throttle3for9scheduler6latestAA10PublishersO8ThrottleVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__SbtAA0I0Rd__lF";
    let latest = arch.operator(name, p, throttle_ty, &[interval.at(), h, 1, ty, q_ty, wt, sched_wt]);
    let first = arch.operator(name, p, throttle_ty, &[interval.at(), h, 0, ty, q_ty, wt, sched_wt]);
    let delay_ty = metadata_for(&super::time::DELAY, &[ty, q_ty]);
    let name = "_$s7Combine9PublisherPAAE5delay3for9tolerance9scheduler7optionsAA10PublishersO5DelayVy_xqd__G17SchedulerTimeType_6StrideQYd___APSgqd__0J7OptionsQyd__SgtAA0J0Rd__lF";
    let delayed = arch.operator(name, p, delay_ty, &[interval.at(), 0, h, 0, ty, q_ty, wt, sched_wt]);
    let (c1, d) = arch.sink(debounce_ty, debounced.at());
    let (c2, l) = arch.sink(throttle_ty, latest.at());
    let (c3, f) = arch.sink(throttle_ty, first.at());
    let (c4, late) = arch.sink(delay_ty, delayed.at());
    let start = Instant::now();
    for v in 1..=4 {
        arch.send(subject, v);
    }
    // Only meaningful when the machine got through the burst within the interval.
    let quick = start.elapsed() < Duration::from_millis(250);
    if quick {
        assert!(ints(&d).is_empty() && ints(&late).is_empty());
    }
    eventually("the delayed values", || ints(&late).len() == 4 && !ints(&d).is_empty() && ints(&l).len() >= 2);
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert_eq!(ints(&late), [1, 2, 3, 4]);
    if quick {
        assert_eq!((ints(&d), ints(&l), ints(&f)), (vec![4], vec![1, 4], vec![1, 2]));
    }
    for c in [c1, c2, c3, c4, subject] {
        release(c);
    }
}

#[test]
fn a_silent_upstream_times_out() {
    let arch = Arch::Intel;
    let (q, q_ty) = queue();
    let holder = [q];
    let (subject, ty) = arch.passthrough(int(), never());
    let source = [subject];
    let result = metadata_for(&super::time::TIMEOUT, &[ty, q_ty]);
    let interval = milliseconds(arch, 30);
    let name = "_$s7Combine9PublisherPAAE7timeout_9scheduler7options11customErrorAA10PublishersO7TimeoutVy_xqd__G17SchedulerTimeType_6StrideQYd___qd__0J7OptionsQyd__Sg7FailureQzycSgtAA0J0Rd__lF";
    let args = [interval.at(), holder.as_ptr() as u64, 0, 0, 0, ty, q_ty, publisher_wt(ty), conforms(q_ty, proto_scheduler())];
    let p = arch.operator(name, source.as_ptr() as u64, result, &args);
    let app = AppSubscriber::attach(result, p.at(), 0);
    app.request(UNLIMITED);
    eventually("the timeout", || app.finished());
    release(subject);
}

/// An app's own scheduler with a clock of its own: time is an `Int` that jumps to whatever is
/// scheduled, as test schedulers' does.
#[test]
fn an_app_scheduler_is_asked_in_its_own_time() {
    let _ = symbols();
    // Its time type is a dispatch queue's, whose strides are plain integers.
    let time = type_of("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV", &[]);
    let d = gtype::plain_descriptor(module(), "AppScheduler", false);
    conformance::define(d, proto_scheduler(), None, |_| {
        let time = type_of("_$sSo17OS_dispatch_queueC8DispatchE17SchedulerTimeTypeV", &[]);
        vec![
            (slot(SCHED_TIME), time),
            (slot(SCHED_OPTIONS), known_type("Sb")),
            (slot(SCHED_TIME_STRIDEABLE), conforms(time, known_protocol("Sx"))),
            (slot(SCHED_NOW), crate::swift_entry_addr!(obuntu_aot_test_sched_now) as u64),
            (slot(SCHED_MIN_TOLERANCE), crate::swift_entry_addr!(obuntu_aot_test_sched_tolerance) as u64),
            (slot(SCHED_AFTER), crate::swift_entry_addr!(obuntu_aot_test_sched_after) as u64),
        ]
    });
    assert_ne!(time, 0);
    let sched_ty = crate::tuple_meta::host_struct_metadata(d as *const c_void, &[], &[int() as usize]) as u64;
    let arch = Arch::Intel;
    let (subject, ty) = arch.passthrough(int(), never());
    let (source, sched) = ([subject], Slot::int(0));
    let result = metadata_for(&super::time::DELAY, &[ty, sched_ty]);
    let by = milliseconds(arch, 1);
    let name = "_$s7Combine9PublisherPAAE5delay3for9tolerance9scheduler7optionsAA10PublishersO5DelayVy_xqd__G17SchedulerTimeType_6StrideQYd___APSgqd__0J7OptionsQyd__SgtAA0J0Rd__lF";
    let args = [by.at(), 0, sched.at(), 0, ty, sched_ty, publisher_wt(ty), conforms(sched_ty, proto_scheduler())];
    let p = arch.operator(name, source.as_ptr() as u64, result, &args);
    let (c, log) = arch.sink(result, p.at());
    arch.send(subject, 1);
    arch.send(subject, 2);
    assert_eq!(ints(&log), [1, 2]);
    assert_eq!(*lock(&ASKED), [(1_001_000, 7), (2_001_000, 7)]);
    release(c);
    release(subject);
}

const OBSERVE: &str = "_$s10Foundation27_KeyValueCodingAndObservingPAAE7observe_7options13changeHandlerAA05NSKeyC11ObservationCs0B4PathCyxqd__G_So0kcF7OptionsVyx_AA0kC14ObservedChangeVyqd__GtctlF";
const KVO_PUBLISHER: &str = "_$s10Foundation37_KeyValueCodingAndObservingPublishingPAASo8NSObjectCRbzrlE9publisher3for7optionsAeAE0bcF9PublisherVy_xqd__Gs0B4PathCyxqd__G_So05NSKeycF7OptionsVtlF";

/// An Objective-C object with an observable integer property `level`, and a key path to it.
struct Leveled {
    object: u64,
    kp: u64,
}
impl Leveled {
    const OFFSET: u64 = 32;
    fn new() -> Leveled {
        use obuntu_abi_objc::runtime::*;
        extern "C" fn level(this: u64, _sel: u64) -> u64 {
            rd64(this + Leveled::OFFSET)
        }
        static CLASS: OnceLock<u64> = OnceLock::new();
        let class = *CLASS.get_or_init(|| {
            let c = objc_allocateClassPair(ns_object_class(), c"_OBLeveledTest".as_ptr(), 0);
            class_addMethod(c, obuntu_abi_objc::selector::intern_sel("level"), level as *const c_void, c"q@:".as_ptr());
            objc_registerClassPair(c);
            c as u64
        });
        let object = class_createInstance(class as *mut c_void as _, 64) as u64;
        wr64(object + Self::OFFSET, 1);
        let pattern = keypath::tests::pattern("So8NSObjectC", "Si", &[Ok(3 << 24 | 0x80_0000 | Self::OFFSET as u32)]);
        arena::set_rel(pattern as u64 + 16, c"level".as_ptr() as u64);
        Leveled { object, kp: keypath::swift_getKeyPath(pattern, std::ptr::null()) as u64 }
    }
    fn assign(&self, v: u64) {
        let key = obuntu_abi_foundation::strings::nsstring_from_str("level") as u64;
        super::sources::message(self.object, "willChangeValueForKey:", [key, 0, 0, 0]);
        wr64(self.object + Self::OFFSET, v);
        super::sources::message(self.object, "didChangeValueForKey:", [key, 0, 0, 0]);
        release(key);
    }
}

#[test]
fn a_property_is_published_through_key_value_observing() {
    for arch in BOTH {
        let o = Leveled::new();
        let ty = metadata_for(&super::kvo::KVO, &[keypath::root_type(o.kp), int()]);
        // [.initial, .new], then [.new] alone
        for (options, expect) in [(5, vec![1, 2, 3]), (1, vec![2, 3])] {
            wr64(o.object + Leveled::OFFSET, 1);
            let p = Slot::uninit(ty, |out| {
                arch.call(KVO_PUBLISHER, o.object, out, &[o.kp, options]);
            });
            let (c, log) = arch.sink(ty, p.at());
            o.assign(2);
            o.assign(3);
            assert_eq!(ints(&log), expect, "{arch:?}");
            arch.call(CANCEL, c, 0, &[]);
            o.assign(4);
            assert_eq!(ints(&log), expect, "nothing after cancelling");
            release(c);
        }
    }
}

#[test]
fn observing_reports_the_old_and_new_value_until_invalidated() {
    const NEW: &str = "_$s10Foundation24NSKeyValueObservedChangeV03newC0xSgvg";
    const OLD: &str = "_$s10Foundation24NSKeyValueObservedChangeV03oldC0xSgvg";
    for arch in BOTH {
        let o = Leveled::new();
        let holder = [o.object];
        let log = new_log();
        let kept = log.clone();
        let change_ty = type_of("_$s10Foundation24NSKeyValueObservedChangeV", &[int()]);
        let (f, ctx) = swift_closure(move |f| {
            let field = |name| {
                let v = Slot::uninit(optional_of(int()), |out| {
                    arch.call(name, f.arg(1), out, &[change_ty]);
                });
                (!is_nil(int(), v.at())).then(|| rd64(v.at()))
            };
            lock(&kept).push((rd64(f.arg(0)), field(OLD), field(NEW)));
        });
        // [.new, .old]
        let observation = arch.call(OBSERVE, holder.as_ptr() as u64, 0, &[o.kp, 3, f, ctx]).ints[0];
        o.assign(7);
        o.assign(9);
        assert_eq!(*lock(&log), [(o.object, Some(1), Some(7)), (o.object, Some(7), Some(9))], "{arch:?}");
        arch.call("_$s10Foundation21NSKeyValueObservationC10invalidateyyF", observation, 0, &[]);
        o.assign(11);
        assert_eq!(lock(&log).len(), 2);
        release(observation);
        release(ctx);
    }
}
