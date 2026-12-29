//! What a view has going for as long as it is there: the work of `.task`, and what
//! `onGeometryChange` last measured. Both are told apart by their place in the view tree.

use crate::layout::{Item, Rect};
use crate::swift::{values_equal, Closure, Value};
use obuntu_abi_swift::concurrency::task;
use std::collections::HashMap;
use std::rc::Rc;

/// `.task`, `.task(id:)`.
pub struct TaskSpec {
    pub action: Closure,
    pub priority: u8,
    /// The value that has the work start over when it changes, and its `Equatable` witnesses.
    pub id: Option<(Value, usize)>,
}

/// One that was started: called off when the view goes.
pub struct Running {
    task: u64,
    id: Option<Value>,
}
impl Running {
    fn start(spec: &TaskSpec) -> Running {
        let task = task::start_on_main(spec.action.func as u64, spec.action.ctx as u64, spec.priority);
        Running { task, id: spec.id.as_ref().map(|i| i.0.clone()) }
    }
    fn is_for(&self, spec: &TaskSpec) -> bool {
        match (&self.id, &spec.id) {
            (Some(was), Some((is, equatable))) => was.meta == is.meta && values_equal(was.addr(), is.addr(), is.meta, *equatable),
            (None, None) => true,
            _ => false,
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        task::call_off(self.task);
    }
}

/// The tasks to have after an evaluation: those that go on, and new ones for the rest.
pub fn settle(mut before: HashMap<Vec<u32>, Running>, wanted: Vec<(Vec<u32>, Rc<TaskSpec>)>) -> HashMap<Vec<u32>, Running> {
    let mut now = HashMap::new();
    for (path, spec) in wanted {
        // The old one is called off before the new one starts.
        let old = before.remove(&path).filter(|r| r.is_for(&spec));
        let one = old.unwrap_or_else(|| Running::start(&spec));
        now.insert(path, one);
    }
    now
}

/// `onGeometryChange(for:of:action:)`.
pub struct GeometrySpec {
    pub path: Vec<u32>,
    pub value: Closure,
    pub action: Closure,
    pub value_type: usize,
    pub equatable: usize,
}

/// The calls to make for views whose measured value is not what it was, and the values now.
pub fn measure(items: &[Item], before: &HashMap<Vec<u32>, Value>) -> (HashMap<Vec<u32>, Value>, Vec<Box<dyn FnOnce()>>) {
    fn look(items: &[Item], found: &mut Vec<(Rect, Rc<GeometrySpec>)>) {
        for i in items {
            match i {
                Item::Geometry { rect, spec } => found.push((*rect, spec.clone())),
                Item::Masked { content, mask } => {
                    look(content, found);
                    look(mask, found);
                }
                Item::Filtered { content, .. } | Item::Blended { content, .. } => look(content, found),
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    look(items, &mut found);
    let (mut now, mut calls) = (HashMap::new(), Vec::<Box<dyn FnOnce()>>::new());
    for (r, spec) in found {
        let proxy = [r.x, r.y, r.w, r.h];
        let value = Value::init_with(spec.value_type, |to| {
            spec.value.call(to, &[proxy.as_ptr() as u64], &[]);
        });
        let same = before.get(&spec.path).is_some_and(|b| b.meta == value.meta && values_equal(b.addr(), value.addr(), value.meta, spec.equatable));
        if !same {
            let (spec, value) = (spec.clone(), value.clone());
            calls.push(Box::new(move || {
                spec.action.call(0, &[value.addr() as u64], &[]);
            }));
        }
        now.insert(spec.path.clone(), value);
    }
    (now, calls)
}
