//! `NSGridView`: views in rows and columns that are as large as what is in them.
//!
//! Its rows and columns take part in layout as items of their own, so what is in the grid lines up
//! by the same equations as everything else. Not provided: grids of interface files, and moving
//! rows and columns.

use obuntu_abi_foundation::attributed::NSRange;
use super::*;

const INHERITED: usize = 0;
const NONE: usize = 1;
/// Leading, or at the top.
const START: usize = 2;
/// Trailing, or at the bottom.
const END: usize = 3;
const CENTER: usize = 4;
const FILLS: usize = 5;
const BY_FIRST_BASELINE: usize = 2;
const BY_LAST_BASELINE: usize = 3;
/// `NSGridViewSizeForContent`.
const FOR_CONTENT: f64 = f64::MIN_POSITIVE;
const APART: f64 = 6.0;

pub(super) static GRIDS: AtomicBool = AtomicBool::new(false);

struct Grid {
    rows: Vec<Held>,
    columns: Vec<Held>,
    /// By row, then column. Cells that were made one are the same.
    cells: Vec<Vec<Held>>,
    apart: [f64; 2],
    place: [usize; 2],
    lines: usize,
}
impl Default for Grid {
    fn default() -> Grid {
        Grid { rows: Vec::new(), columns: Vec::new(), cells: Vec::new(), apart: [APART; 2], place: [START, END], lines: NONE }
    }
}
/// A row or a column.
struct Line {
    grid: Weak,
    size: f64,
    before: f64,
    after: f64,
    place: usize,
    lines: usize,
    hidden: bool,
}
impl Default for Line {
    fn default() -> Line {
        Line { grid: Weak::default(), size: FOR_CONTENT, before: 0.0, after: 0.0, place: INHERITED, lines: INHERITED, hidden: false }
    }
}
#[derive(Default)]
struct Cell {
    grid: Weak,
    content: Held,
    place: [usize; 2],
    lines: usize,
    own: Vec<Held>,
}

fn grid<R>(o: Id, f: impl FnOnce(&mut Grid) -> R) -> R {
    GRIDS.store(true, SeqCst);
    with::<Grid, _>(props::companion::<Grid>(o, "grid"), f)
}
fn line<R>(o: Id, f: impl FnOnce(&mut Line) -> R) -> R {
    with::<Line, _>(o, f)
}
fn cell<R>(o: Id, f: impl FnOnce(&mut Cell) -> R) -> R {
    with::<Cell, _>(o, f)
}
fn new_line(g: Id, name: &str) -> Held {
    Held::new(make(class(name), Line { grid: Weak::new(g), ..Default::default() }))
}
fn new_cell(g: Id) -> Held {
    Held::new(make(class("NSGridCell"), Cell { grid: Weak::new(g), ..Default::default() }))
}
/// What stands for an empty cell in lists of views.
fn no_view() -> Id {
    static NO_VIEW: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *NO_VIEW.get_or_init(|| objc_retain(crate::views::make_view_with_frame(CGRect::default())) as usize) as Id
}
extern "C-unwind" fn ce_no_view(_: Id, _: Sel) -> Id {
    no_view()
}
fn fill(c: Id, v: Id) {
    let v = if v == no_view() || is_a(v, "NSNull") { NIL } else { v };
    let (g, old) = cell(c, |c| (c.grid.held(), std::mem::replace(&mut c.content, Held::new(v))));
    if !old.get().is_null() && old.get() != v {
        send(old.get(), "removeFromSuperview", &[]);
    }
    if !v.is_null() {
        props::store(v, TRANSLATES, Kind::Int, 0);
        if view(v).is_none_or(|x| x.superview != g.get() as usize) {
            send(g.get(), "addSubview:", &[v as usize]);
        }
    }
    changed();
}

// ---------------------------------------------------------------- Rows and columns

/// Makes the grid at least this large.
fn grow(g: Id, rows: usize, columns: usize) {
    let (had_rows, had_columns) = grid(g, |g| (g.rows.len(), g.columns.len()));
    for _ in had_columns..columns {
        put_column(g, usize::MAX);
    }
    for _ in had_rows..rows {
        put_row(g, usize::MAX);
    }
}
fn put_row(g: Id, at: usize) -> Id {
    let n = grid(g, |g| g.columns.len());
    let (new, cells) = (new_line(g, "NSGridRow"), (0..n).map(|_| new_cell(g)).collect());
    let o = new.get();
    grid(g, |g| {
        let at = at.min(g.rows.len());
        g.rows.insert(at, new);
        g.cells.insert(at, cells);
    });
    changed();
    o
}
fn put_column(g: Id, at: usize) -> Id {
    let n = grid(g, |g| g.rows.len());
    let (new, cells) = (new_line(g, "NSGridColumn"), (0..n).map(|_| new_cell(g)).collect::<Vec<_>>());
    let o = new.get();
    grid(g, |g| {
        let at = at.min(g.columns.len());
        g.columns.insert(at, new);
        for (row, c) in g.cells.iter_mut().zip(cells) {
            row.insert(at, c);
        }
    });
    changed();
    o
}
fn cell_at(g: Id, column: usize, row: usize) -> Id {
    grid(g, |g| g.cells.get(row).and_then(|r| r.get(column)).map_or(NIL, Held::get))
}
fn fill_row(g: Id, row: usize, views: &[Id]) {
    grow(g, row + 1, views.len());
    views.iter().enumerate().for_each(|(i, v)| fill(cell_at(g, i, row), *v));
}
fn fill_column(g: Id, column: usize, views: &[Id]) {
    grow(g, views.len(), column + 1);
    views.iter().enumerate().for_each(|(i, v)| fill(cell_at(g, column, i), *v));
}
fn new_grid(c: Id) -> Id {
    let g = objc_autorelease(send(send(c, "alloc", &[]), "init", &[]));
    props::store(g, TRANSLATES, Kind::Int, 0);
    grid(g, |_| ());
    g
}
extern "C-unwind" fn gr_with_views(c: Id, _: Sel, rows: Id) -> Id {
    let g = new_grid(c);
    list(rows).into_iter().enumerate().for_each(|(i, row)| fill_row(g, i, &list(row)));
    g
}
extern "C-unwind" fn gr_with_size(c: Id, _: Sel, columns: isize, rows: isize) -> Id {
    let g = new_grid(c);
    grow(g, rows.max(0) as usize, columns.max(0) as usize);
    g
}
extern "C-unwind" fn gr_rows(g: Id, _: Sel) -> isize {
    grid(g, |g| g.rows.len() as isize)
}
extern "C-unwind" fn gr_columns(g: Id, _: Sel) -> isize {
    grid(g, |g| g.columns.len() as isize)
}
fn nth(g: Id, all: impl FnOnce(&Grid) -> &Vec<Held>, i: isize) -> Id {
    grid(g, |g| all(g).get(i as usize).map(Held::get)).unwrap_or_else(|| {
        obuntu_abi_foundation::extras::raise("NSRangeException", &format!("*** NSGridView: {i} is beyond bounds"));
        NIL
    })
}
extern "C-unwind" fn gr_row(g: Id, _: Sel, i: isize) -> Id {
    nth(g, |g| &g.rows, i)
}
extern "C-unwind" fn gr_column(g: Id, _: Sel, i: isize) -> Id {
    nth(g, |g| &g.columns, i)
}
extern "C-unwind" fn gr_index_of_row(g: Id, _: Sel, r: Id) -> isize {
    grid(g, |g| g.rows.iter().position(|x| x.get() == r)).map_or(NOT_FOUND as isize, |i| i as isize)
}
extern "C-unwind" fn gr_index_of_column(g: Id, _: Sel, c: Id) -> isize {
    grid(g, |g| g.columns.iter().position(|x| x.get() == c)).map_or(NOT_FOUND as isize, |i| i as isize)
}
extern "C-unwind" fn gr_cell(g: Id, _: Sel, column: isize, row: isize) -> Id {
    cell_at(g, column as usize, row as usize)
}
/// The cell a view is in, or is somewhere inside of.
extern "C-unwind" fn gr_cell_for(g: Id, _: Sel, v: Id) -> Id {
    let over = above(v as usize);
    let all: Vec<Id> = grid(g, |g| g.cells.iter().flatten().map(Held::get).collect());
    all.into_iter().find(|&c| over.contains(&(cell(c, |c| c.content.get()) as usize))).unwrap_or(NIL)
}
extern "C-unwind" fn gr_add_row(g: Id, _: Sel, views: Id) -> Id {
    let (at, views) = (grid(g, |g| g.rows.len()), list(views));
    let r = put_row(g, at);
    fill_row(g, at, &views);
    r
}
extern "C-unwind" fn gr_insert_row(g: Id, _: Sel, at: isize, views: Id) -> Id {
    let (at, views) = (at.max(0) as usize, list(views));
    let r = put_row(g, at);
    fill_row(g, at.min(grid(g, |g| g.rows.len()) - 1), &views);
    r
}
extern "C-unwind" fn gr_add_column(g: Id, _: Sel, views: Id) -> Id {
    let (at, views) = (grid(g, |g| g.columns.len()), list(views));
    let c = put_column(g, at);
    fill_column(g, at, &views);
    c
}
extern "C-unwind" fn gr_insert_column(g: Id, _: Sel, at: isize, views: Id) -> Id {
    let (at, views) = (at.max(0) as usize, list(views));
    let c = put_column(g, at);
    fill_column(g, at.min(grid(g, |g| g.columns.len()) - 1), &views);
    c
}
/// Their views go with them, but for those of cells that reach further.
extern "C-unwind" fn gr_remove_row(g: Id, _: Sel, i: isize) {
    let gone = grid(g, |g| ((i as usize) < g.rows.len()).then(|| (g.rows.remove(i as usize), g.cells.remove(i as usize))));
    let Some((_row, cells)) = gone else { return };
    empty(g, cells);
}
extern "C-unwind" fn gr_remove_column(g: Id, _: Sel, i: isize) {
    let i = i as usize;
    let gone = grid(g, |g| (i < g.columns.len()).then(|| (g.columns.remove(i), g.cells.iter_mut().map(|r| r.remove(i)).collect::<Vec<_>>())));
    let Some((_column, cells)) = gone else { return };
    empty(g, cells);
}
fn empty(g: Id, cells: Vec<Held>) {
    let stays: Vec<Id> = grid(g, |g| g.cells.iter().flatten().map(Held::get).collect());
    cells.iter().filter(|c| !stays.contains(&c.get())).for_each(|c| fill(c.get(), NIL));
    changed();
}
fn merge(g: Id, columns: NSRange, rows: NSRange) {
    let extra = grid(g, |g| {
        let (right, foot) = ((columns.location + columns.length).min(g.columns.len()), (rows.location + rows.length).min(g.rows.len()));
        if columns.location >= right || rows.location >= foot {
            return Vec::new();
        }
        let first = g.cells[rows.location][columns.location].clone();
        let mut extra = Vec::new();
        for r in rows.location..foot {
            for c in columns.location..right {
                extra.push(std::mem::replace(&mut g.cells[r][c], first.clone()));
            }
        }
        extra.retain(|c| c.get() != first.get());
        extra
    });
    empty(g, extra);
}
extern "C-unwind" fn gr_merge(g: Id, _: Sel, columns: NSRange, rows: NSRange) {
    merge(g, columns, rows);
}
extern "C-unwind" fn ro_merge(r: Id, s: Sel, columns: NSRange) {
    let g = line(r, |r| r.grid.held());
    let at = gr_index_of_row(g.get(), s, r) as usize;
    merge(g.get(), columns, NSRange { location: at, length: 1 });
}
extern "C-unwind" fn co_merge(c: Id, s: Sel, rows: NSRange) {
    let g = line(c, |c| c.grid.held());
    let at = gr_index_of_column(g.get(), s, c) as usize;
    merge(g.get(), NSRange { location: at, length: 1 }, rows);
}

macro_rules! values {
    ($of:ident: $($get:ident $set:ident $t:ty = |$x:ident| $field:expr;)*) => {$(
        extern "C-unwind" fn $get(o: Id, _: Sel) -> $t {
            $of(o, |$x| $field)
        }
        extern "C-unwind" fn $set(o: Id, _: Sel, v: $t) {
            $of(o, |$x| $field = v);
            changed();
        }
    )*};
}
values! { grid:
    gr_row_apart gr_set_row_apart f64 = |x| x.apart[1];
    gr_column_apart gr_set_column_apart f64 = |x| x.apart[0];
    gr_x gr_set_x usize = |x| x.place[0];
    gr_y gr_set_y usize = |x| x.place[1];
    gr_lines gr_set_lines usize = |x| x.lines;
}
values! { line:
    li_size li_set_size f64 = |x| x.size;
    li_before li_set_before f64 = |x| x.before;
    li_after li_set_after f64 = |x| x.after;
    li_place li_set_place usize = |x| x.place;
    li_lines li_set_lines usize = |x| x.lines;
}
values! { cell:
    ce_x ce_set_x usize = |x| x.place[0];
    ce_y ce_set_y usize = |x| x.place[1];
    ce_lines ce_set_lines usize = |x| x.lines;
}
extern "C-unwind" fn li_grid(o: Id, _: Sel) -> Id {
    objc_autorelease(objc_retain(line(o, |l| l.grid.held()).get()))
}
extern "C-unwind" fn li_hidden(o: Id, _: Sel) -> bool {
    line(o, |l| l.hidden)
}
extern "C-unwind" fn li_set_hidden(o: Id, _: Sel, hidden: bool) {
    line(o, |l| l.hidden = hidden);
    let g = line(o, |l| l.grid.held());
    // What is in rows and columns that are hidden is so too.
    let all: Vec<(Id, bool)> = {
        let (rows, columns, cells) = grid(g.get(), |g| (g.rows.clone(), g.columns.clone(), g.cells.clone()));
        let away = |l: &Held| line(l.get(), |l| l.hidden);
        cells.iter().zip(&rows).flat_map(|(cells, r)| cells.iter().zip(&columns).map(|(c, k)| (c.get(), away(r) || away(k))).collect::<Vec<_>>()).collect()
    };
    for &(c, _) in &all {
        let v = cell(c, |c| c.content.get());
        // One that reaches over several is there while any of them is.
        let away = all.iter().filter(|x| x.0 == c).all(|x| x.1);
        if !v.is_null() && view(v).is_some_and(|v| v.hidden != away) {
            send(v, "setHidden:", &[away as usize]);
        }
    }
    changed();
}
extern "C-unwind" fn li_cells(o: Id, s: Sel) -> isize {
    let g = li_grid(o, s);
    if is_a(o, "NSGridRow") { gr_columns(g, s) } else { gr_rows(g, s) }
}
extern "C-unwind" fn li_cell(o: Id, s: Sel, i: isize) -> Id {
    let g = li_grid(o, s);
    if is_a(o, "NSGridRow") { cell_at(g, i as usize, gr_index_of_row(g, s, o) as usize) } else { cell_at(g, gr_index_of_column(g, s, o) as usize, i as usize) }
}
extern "C-unwind" fn ce_content(c: Id, _: Sel) -> Id {
    cell(c, |c| c.content.get())
}
extern "C-unwind" fn ce_set_content(c: Id, _: Sel, v: Id) {
    fill(c, v);
}
fn place_of(c: Id) -> Option<(Held, usize, usize)> {
    let g = cell(c, |c| c.grid.held());
    let (row, column) = grid(g.get(), |g| g.cells.iter().enumerate().find_map(|(r, cells)| Some((r, cells.iter().position(|x| x.get() == c)?))))?;
    Some((g, row, column))
}
extern "C-unwind" fn ce_row(c: Id, _: Sel) -> Id {
    place_of(c).map_or(NIL, |(g, r, _)| grid(g.get(), |g| g.rows[r].get()))
}
extern "C-unwind" fn ce_column(c: Id, _: Sel) -> Id {
    place_of(c).map_or(NIL, |(g, _, k)| grid(g.get(), |g| g.columns[k].get()))
}
extern "C-unwind" fn ce_own(c: Id, _: Sel) -> Id {
    array(cell(c, |c| c.own.clone()).iter().map(Held::get).collect())
}
extern "C-unwind" fn ce_set_own(c: Id, _: Sel, all: Id) {
    let new: Vec<Held> = list(all).into_iter().map(Held::new).collect();
    let old = cell(c, |c| std::mem::replace(&mut c.own, new.clone()));
    old.iter().for_each(|k| set_active(k.get(), false));
    new.iter().for_each(|k| set_active(k.get(), true));
}

// ---------------------------------------------------------------- Layout

/// The views in a grid.
pub(super) fn contents(g: usize) -> Vec<usize> {
    let cells: Vec<Held> = grid(g as Id, |g| g.cells.iter().flatten().cloned().collect());
    cells.iter().map(|c| cell(c.get(), |c| c.content.get()) as usize).filter(|v| *v != 0).collect()
}
/// The equations of a grid.
pub(super) fn arrange(v: usize, add: &mut dyn FnMut(Equation)) {
    use Relation::*;
    /// What is in a cell fits in it.
    const FITS: f32 = REQUIRED;
    let (rows, columns, cells, apart, place, lines) = grid(v as Id, |g| (g.rows.clone(), g.columns.clone(), g.cells.clone(), g.apart, g.place, g.lines));
    let mut tie = |a: (Terms, f64), r: Relation, b: (Terms, f64), by: f64, p: f32| add(equation(a, r, b, 1.0, by, p));
    let sides = [(LEFT, RIGHT, WIDTH, CENTER_X), (TOP, BOTTOM, HEIGHT, CENTER_Y)];
    for (all, axis) in [(&columns, 0), (&rows, 1)] {
        let (start, end, length, _) = sides[axis];
        let mut before: Option<(usize, f64)> = None;
        for o in all.iter().map(|o| o.get() as usize) {
            let (hidden, size, lead, trail) = line(o as Id, |l| (l.hidden, l.size, l.before, l.after));
            if hidden {
                continue;
            }
            match before {
                None => tie(attribute(o, start), Equal, attribute(v, start), lead, REQUIRED),
                Some((b, trail)) => tie(attribute(o, start), Equal, attribute(b, end), trail + apart[axis] + lead, REQUIRED),
            }
            tie(attribute(o, length), GreaterOrEqual, NOTHING, 0.0, REQUIRED);
            if size == FOR_CONTENT {
                tie(attribute(o, length), Equal, NOTHING, 0.0, SMALL);
            } else {
                tie(attribute(o, length), Equal, NOTHING, size, REQUIRED);
            }
            before = Some((o, trail));
        }
        match before {
            None => tie(attribute(v, length), Equal, NOTHING, 0.0, LOOSE),
            Some((o, trail)) => {
                tie(attribute(v, end), GreaterOrEqual, attribute(o, end), trail, REQUIRED);
                tie(attribute(v, end), Equal, attribute(o, end), trail, LOOSE);
            }
        }
    }
    let shown = |l: &Held| !line(l.get(), |l| l.hidden);
    let mut done: Vec<Id> = Vec::new();
    for (r, row) in cells.iter().enumerate() {
        let mut lined_up: Option<usize> = None;
        for c in row.iter().map(Held::get) {
            if done.contains(&c) {
                continue;
            }
            done.push(c);
            let (content, own, by_lines, has_own) = cell(c, |c| (c.content.get() as usize, c.place, c.lines, !c.own.is_empty()));
            if content == 0 || view(content as Id).is_none_or(|x| x.superview != v) {
                continue;
            }
            // From the first to the last that it reaches over.
            let over = |all: &[Held], has: &dyn Fn(usize) -> bool| {
                let mut all = all.iter().enumerate().filter(|(i, l)| has(*i) && shown(l)).map(|(_, l)| l.get() as usize);
                let first = all.next()?;
                Some((first, all.last().unwrap_or(first)))
            };
            let wide = over(&columns, &|k| cells.iter().any(|row| row[k].get() == c));
            let tall = over(&rows, &|k| cells[k].iter().any(|x| x.get() == c));
            let (Some(wide), Some(tall)) = (wide, tall) else { continue };
            let of = |l: usize| line(l as Id, |l| (l.place, l.lines));
            let first_set = |all: [usize; 3]| all.into_iter().find(|p| *p != INHERITED).unwrap_or(NONE);
            let by_lines = first_set([by_lines, of(tall.0).1, lines]);
            for (axis, (from, to)) in [wide, tall].into_iter().enumerate() {
                let (start, end, _, middle) = sides[axis];
                tie(attribute(content, start), GreaterOrEqual, attribute(from, start), 0.0, FITS);
                tie(attribute(content, end), LessOrEqual, attribute(to, end), 0.0, FITS);
                if has_own {
                    continue;
                }
                if axis == 1 && matches!(by_lines, BY_FIRST_BASELINE | BY_LAST_BASELINE) {
                    let line = if by_lines == BY_FIRST_BASELINE { FIRST_BASELINE } else { LAST_BASELINE };
                    match lined_up {
                        Some(other) => tie(attribute(content, line), Equal, attribute(other, line), 0.0, LINED_UP),
                        None => lined_up = Some(content),
                    }
                    continue;
                }
                let how = first_set([own[axis], of(from).0, place[axis]]);
                if matches!(how, START | FILLS) {
                    tie(attribute(content, start), Equal, attribute(from, start), 0.0, LINED_UP);
                }
                if matches!(how, END | FILLS) {
                    tie(attribute(content, end), Equal, attribute(to, end), 0.0, LINED_UP);
                }
                if how == CENTER {
                    let (a, b) = (attribute(from, start).0, attribute(to, end).0);
                    let half = a.into_iter().chain(b).map(|(v, c)| (v, c * 0.5)).collect();
                    tie(attribute(content, middle), Equal, (half, 0.0), 0.0, LINED_UP);
                }
            }
        }
        let _ = r;
    }
}

pub(super) fn register() {
    let g = obuntu_abi_foundation::payload::subclass("NSGridView", "NSView") as Id;
    class_methods(g, &[("gridViewWithViews:", gr_with_views as P), ("gridViewWithNumberOfColumns:rows:", gr_with_size as P)]);
    methods(g, &[
        ("numberOfRows", gr_rows as P),
        ("numberOfColumns", gr_columns as P),
        ("rowAtIndex:", gr_row as P),
        ("columnAtIndex:", gr_column as P),
        ("indexOfRow:", gr_index_of_row as P),
        ("indexOfColumn:", gr_index_of_column as P),
        ("cellAtColumnIndex:rowIndex:", gr_cell as P),
        ("cellForView:", gr_cell_for as P),
        ("addRowWithViews:", gr_add_row as P),
        ("insertRowAtIndex:withViews:", gr_insert_row as P),
        ("addColumnWithViews:", gr_add_column as P),
        ("insertColumnAtIndex:withViews:", gr_insert_column as P),
        ("removeRowAtIndex:", gr_remove_row as P),
        ("removeColumnAtIndex:", gr_remove_column as P),
        ("mergeCellsInHorizontalRange:verticalRange:", gr_merge as P),
        ("xPlacement", gr_x as P),
        ("setXPlacement:", gr_set_x as P),
        ("yPlacement", gr_y as P),
        ("setYPlacement:", gr_set_y as P),
        ("rowAlignment", gr_lines as P),
        ("setRowAlignment:", gr_set_lines as P),
        ("rowSpacing", gr_row_apart as P),
        ("setRowSpacing:", gr_set_row_apart as P),
        ("columnSpacing", gr_column_apart as P),
        ("setColumnSpacing:", gr_set_column_apart as P),
    ]);
    let r = define::<Line>("NSGridRow", "NSObject");
    let c = define::<Line>("NSGridColumn", "NSObject");
    for l in [r, c] {
        methods(l, &[("gridView", li_grid as P), ("numberOfCells", li_cells as P), ("cellAtIndex:", li_cell as P), ("isHidden", li_hidden as P), ("setHidden:", li_set_hidden as P)]);
    }
    methods(r, &[
        ("yPlacement", li_place as P),
        ("setYPlacement:", li_set_place as P),
        ("rowAlignment", li_lines as P),
        ("setRowAlignment:", li_set_lines as P),
        ("height", li_size as P),
        ("setHeight:", li_set_size as P),
        ("topPadding", li_before as P),
        ("setTopPadding:", li_set_before as P),
        ("bottomPadding", li_after as P),
        ("setBottomPadding:", li_set_after as P),
        ("mergeCellsInRange:", ro_merge as P),
    ]);
    methods(c, &[
        ("xPlacement", li_place as P),
        ("setXPlacement:", li_set_place as P),
        ("width", li_size as P),
        ("setWidth:", li_set_size as P),
        ("leadingPadding", li_before as P),
        ("setLeadingPadding:", li_set_before as P),
        ("trailingPadding", li_after as P),
        ("setTrailingPadding:", li_set_after as P),
        ("mergeCellsInRange:", co_merge as P),
    ]);
    let c = define::<Cell>("NSGridCell", "NSObject");
    class_methods(c, &[("emptyContentView", ce_no_view as P)]);
    methods(c, &[
        ("contentView", ce_content as P),
        ("setContentView:", ce_set_content as P),
        ("row", ce_row as P),
        ("column", ce_column as P),
        ("xPlacement", ce_x as P),
        ("setXPlacement:", ce_set_x as P),
        ("yPlacement", ce_y as P),
        ("setYPlacement:", ce_set_y as P),
        ("rowAlignment", ce_lines as P),
        ("setRowAlignment:", ce_set_lines as P),
        ("customPlacementConstraints", ce_own as P),
        ("setCustomPlacementConstraints:", ce_set_own as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(w: f64, h: f64) -> Id {
        let v = crate::views::make_view_with_frame(CGRect::default());
        for (a, n) in [(WIDTH, w), (HEIGHT, h)] {
            let k = send(class("NSLayoutConstraint"), "new", &[]);
            constraint(k, |c| (c.first, c.attributes, c.constant, c.priority, c.multiplier) = (Weak::new(v), [a, 0], n, REQUIRED, 1.0));
            set_active(k, true);
        }
        v
    }
    #[test]
    fn a_grid_is_as_large_as_what_is_in_it() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let s = std::ptr::null();
        let all = [[block(30.0, 10.0), block(50.0, 20.0)], [block(70.0, 12.0), block(20.0, 8.0)]];
        let g = gr_with_views(class("NSGridView"), s, array(all.iter().map(|r| array(r.to_vec())).collect()));
        let at = |v: Id, frames: &HashMap<usize, CGRect>| {
            let r = frames[&(v as usize)];
            [r.origin.x, r.origin.y, r.size.width, r.size.height]
        };
        let frames = solve(g as usize, Size::Least);
        // Columns of 70 and 50, rows of 20 and 12, six apart; to the left and at the foot.
        assert_eq!(at(g, &frames), [0.0, 0.0, 126.0, 38.0]);
        assert_eq!(at(all[0][0], &frames), [0.0, 10.0, 30.0, 10.0]);
        assert_eq!(at(all[1][1], &frames), [76.0, 30.0, 20.0, 8.0]);
        // A column as wide as it is told, centred; a row that is hidden takes no room.
        let column = gr_column(g, s, 0);
        li_set_size(column, s, 100.0);
        li_set_place(column, s, CENTER);
        let frames = solve(g as usize, Size::Least);
        assert_eq!((at(all[0][0], &frames)[0], at(g, &frames)[2]), (35.0, 156.0));
        li_set_hidden(gr_row(g, s, 0), s, true);
        let frames = solve(g as usize, Size::Least);
        assert_eq!(at(g, &frames)[3], 12.0);
        assert!(view(all[0][1]).unwrap().hidden && !view(all[1][1]).unwrap().hidden);
        li_set_hidden(gr_row(g, s, 0), s, false);
        // Over both columns.
        let wide = block(170.0, 5.0);
        gr_add_row(g, s, array(vec![wide]));
        gr_merge(g, s, NSRange { location: 0, length: 2 }, NSRange { location: 2, length: 1 });
        assert_eq!((gr_rows(g, s), cell_at(g, 0, 2)), (3, cell_at(g, 1, 2)));
        let frames = solve(g as usize, Size::Least);
        assert_eq!((at(g, &frames)[2], at(wide, &frames)), (170.0, [0.0, 44.0, 170.0, 5.0]));
        assert_eq!(gr_cell_for(g, s, wide), cell_at(g, 0, 2));
        gr_remove_row(g, s, 2);
        assert_eq!((gr_rows(g, s), view(wide).unwrap().superview), (2, 0));
    }
}
