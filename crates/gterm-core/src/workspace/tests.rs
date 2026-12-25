// SPDX-License-Identifier: GPL-3.0-or-later
// Copied from gimbal-text bdf9adb crates/gt-core/src/workspace/tests.rs
//! The workspace model's tests: the n-column rules through the commands.

use super::*;

fn tab(raw: u64) -> TabId {
    TabId::from_raw(raw)
}

fn window(count: u64) -> Window {
    let mut window = Window::new(tab(0));
    for raw in 1..count {
        window.add_standalone(tab(raw), None);
    }
    window
}

fn select(window: &mut Window, indices: &[usize]) {
    window.selection.selected.fill(false);
    for index in indices {
        window.selection.selected[*index] = true;
    }
    window.selection.anchor = indices.first().copied().unwrap_or(0);
}

fn columns(window: &Window) -> Vec<Vec<TabId>> {
    window.focused_group().unwrap().layout.columns.clone()
}

#[test]
fn a_new_window_has_one_pill_and_one_column() {
    let window = Window::new(tab(0));
    assert_eq!(window.pills.len(), 1);
    assert_eq!(window.focused_tab, tab(0));
    assert_eq!(columns(&window), vec![vec![tab(0)]]);
    assert!(window.check_invariants().is_ok());
}

#[test]
fn splitting_four_pills_makes_two_balanced_columns() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    let group = window.group_split().unwrap();
    assert_eq!(window.pills.len(), 1);
    assert_eq!(window.focused_group().map(|g| g.id), Some(group));
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2)], vec![tab(1), tab(3)]]
    );
    assert_eq!(window.order(), vec![tab(0), tab(2), tab(1), tab(3)]);
    assert_eq!(window.focused_tab, tab(0));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn splitting_needs_two_selected_tabs() {
    let mut window = window(3);
    select(&mut window, &[0]);
    assert_eq!(
        window.group_split(),
        Err(WorkspaceError::NotEnoughTabs { selected: 1 })
    );
}

#[test]
fn splitting_a_selected_pill_and_a_split_merges_all_their_tiles() {
    let mut window = window(5);
    select(&mut window, &[0, 1, 2]);
    window.group_split().unwrap();
    // The split is pill 0; pills 1 and 2 are the two tabs left.
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    assert_eq!(window.pills.len(), 2);
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(1)], vec![tab(2), tab(3)]]
    );
}

#[test]
fn add_tab_to_a_single_pill_makes_a_split() {
    let mut window = window(2);
    window.focus_tab(tab(1)).unwrap();
    window.group_add_tab(0).unwrap();
    assert_eq!(window.pills.len(), 1);
    assert_eq!(columns(&window), vec![vec![tab(0)], vec![tab(1)]]);
    assert_eq!(window.focused_tab, tab(1));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn add_tab_to_a_split_uses_the_shortest_column() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window.add_standalone(tab(4), None);
    window.focus_tab(tab(4)).unwrap();
    window.group_add_tab(0).unwrap();
    assert_eq!(window.pills.len(), 1);
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(4)], vec![tab(1), tab(3)],]
    );
}

#[test]
fn closing_a_tile_rebalances_and_removes_an_empty_column() {
    let mut window = window(6);
    select(&mut window, &[0, 1, 2, 3, 4, 5]);
    window.group_split().unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(4)], vec![tab(1), tab(3), tab(5)]]
    );
    window.tab_close(tab(5)).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(4)], vec![tab(1), tab(3)]]
    );
    window.tab_close(tab(4)).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2)], vec![tab(1), tab(3)]]
    );
    assert!(window.check_invariants().is_ok());
}

#[test]
fn closing_the_last_tile_of_a_group_is_the_groups_job() {
    let mut window = Window::new(tab(0));
    assert_eq!(window.tab_close(tab(0)), Err(WorkspaceError::LastInGroup));
}

#[test]
fn closing_a_split_drops_to_a_single_pill() {
    let mut window = window(2);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    window.tab_close(tab(1)).unwrap();
    assert_eq!(columns(&window), vec![vec![tab(0)]]);
    assert!(!window.focused_group().unwrap().is_split());
    assert!(window.check_invariants().is_ok());
}

#[test]
fn group_close_removes_every_tab_and_focuses_the_next_pill() {
    let mut window = window(3);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    let closed = window.group_close().unwrap();
    assert_eq!(closed.tabs, vec![tab(0), tab(1)]);
    assert_eq!(window.pills.len(), 1);
    assert_eq!(window.focused_tab, tab(2));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn the_last_group_cannot_be_closed_by_the_group_command() {
    let mut window = Window::new(tab(0));
    assert_eq!(window.group_close(), Err(WorkspaceError::LastGroup));
}

#[test]
fn add_column_moves_the_longest_bottom_tile_and_keeps_focus() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    // 2 + 2. Add one column: the rightmost longest column (the right one
    // here) gives its bottom tile, tab 3.
    window.focus_tab(tab(1)).unwrap();
    window.add_column(None).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2)], vec![tab(1)], vec![tab(3)]]
    );
    assert_eq!(window.focused_tab, tab(1));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn add_column_with_all_singles_focuses_the_new_untitled_tab() {
    let mut window = window(2);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    assert_eq!(
        window.add_column(None),
        Err(WorkspaceError::NoSuchTab(tab(0)))
    );
    window.add_column(Some(tab(2))).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0)], vec![tab(1)], vec![tab(2)]]
    );
    assert_eq!(window.focused_tab, tab(2));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn moving_a_tile_right_moves_it_to_the_bottom_and_the_edge_makes_a_column() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window.focus_tab(tab(0)).unwrap();
    window.move_tile(FocusDir::Right).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(2)], vec![tab(1), tab(3), tab(0)]]
    );
    window.focus_tab(tab(0)).unwrap();
    window.move_tile(FocusDir::Right).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(2)], vec![tab(1), tab(3)], vec![tab(0)]]
    );
    assert!(window.check_invariants().is_ok());
}

#[test]
fn moving_a_tile_left_and_up_and_down_obeys_the_edges() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window.focus_tab(tab(3)).unwrap();
    window.move_tile(FocusDir::Left).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(3)], vec![tab(1)]]
    );
    window.focus_tab(tab(3)).unwrap();
    window.move_tile(FocusDir::Up).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(3), tab(2)], vec![tab(1)]]
    );
    window.move_tile(FocusDir::Down).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(3)], vec![tab(1)]]
    );
    assert_eq!(
        window.move_tile(FocusDir::Left),
        Err(WorkspaceError::DropRefused)
    );
}

#[test]
fn focus_moves_between_tiles() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window.focus_tab(tab(0)).unwrap();
    window.focus_dir(FocusDir::Right).unwrap();
    assert_eq!(window.focused_tab, tab(1));
    window.focus_dir(FocusDir::Down).unwrap();
    assert_eq!(window.focused_tab, tab(3));
    window.focus_dir(FocusDir::Up).unwrap();
    assert_eq!(window.focused_tab, tab(1));
    window.focus_dir(FocusDir::Left).unwrap();
    assert_eq!(window.focused_tab, tab(0));
    assert!(window.focus_dir(FocusDir::Left).is_err());
}

#[test]
fn a_new_tile_goes_to_the_shortest_column() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window.show_in_new_tile(tab(9)).unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2), tab(9)], vec![tab(1), tab(3)],]
    );
    assert_eq!(window.focused_tab, tab(9));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn a_new_tile_beside_a_single_tab_makes_a_split() {
    let mut window = window(2);
    window.focus_tab(tab(0)).unwrap();
    window.show_in_new_tile(tab(9)).unwrap();
    assert_eq!(columns(&window), vec![vec![tab(0)], vec![tab(9)]]);
    assert_eq!((window.pills.len(), window.focused_tab), (2, tab(9)));
    assert!(window.check_invariants().is_ok());
}

#[test]
fn every_split_has_a_number_of_its_own() {
    let mut window = window(3);
    for pill in 0..3 {
        window.pill_click(pill).unwrap();
        let new = tab(10 + pill as u64);
        if pill == 1 {
            window.add_column(Some(new)).unwrap();
        } else {
            window.show_in_new_tile(new).unwrap();
        }
        let group = window.focused_group().unwrap();
        assert_eq!(group.title(), format!("Group {}", pill + 1));
        window.check_invariants().unwrap();
    }
}

#[test]
fn a_tile_moves_to_a_tab_of_its_own_after_the_split() {
    let mut window = window(3);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    window.move_to_own_tab(tab(0)).unwrap();
    assert_eq!(window.order(), vec![tab(1), tab(0), tab(2)]);
    assert_eq!((window.pills.len(), window.focused_tab), (3, tab(0)));
    assert!(window.check_invariants().is_ok());
    assert_eq!(
        window.move_to_own_tab(tab(0)),
        Err(WorkspaceError::GroupNotSplit)
    );
}

/// What is typed after a visit to another tab goes where it went before.
#[test]
fn a_pill_brings_back_the_pane_that_had_the_focus() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2]);
    window.group_split().unwrap();
    window.focus_tab(tab(1)).unwrap();
    window.pill_click(1).unwrap();
    assert_eq!(window.focused_tab, tab(3));
    window.pill_click(0).unwrap();
    assert_eq!(window.focused_tab, tab(1));
    // The same after a new tab, and after a visit by the keyboard.
    window.add_standalone(tab(4), None);
    window.pill_click(0).unwrap();
    assert_eq!(window.focused_tab, tab(1));
    window.focus_tab(tab(3)).unwrap();
    window.pill_ctrl_click(0).unwrap();
    assert_eq!(window.focused_tab, tab(1));
    // One that is gone by then can't have it.
    window.pill_click(1).unwrap();
    window.tab_close(tab(1)).unwrap();
    window.pill_click(1).unwrap();
    window.pill_click(0).unwrap();
    assert!(
        window
            .focused_group()
            .unwrap()
            .tabs
            .contains(&window.focused_tab)
    );
    assert!(window.check_invariants().is_ok());
}

#[test]
fn selection_is_cleared_after_a_group_command() {
    let mut window = window(3);
    select(&mut window, &[0, 1]);
    window.group_split().unwrap();
    assert!(!window.selection.any());
    assert_eq!(window.selection.anchor, 0);
}

#[test]
fn a_plain_ctrl_and_shift_click_update_the_pill_selection() {
    let mut window = window(4);
    window.pill_click(1).unwrap();
    assert_eq!(window.focused_tab, tab(1));
    window.pill_ctrl_click(2).unwrap();
    assert!(window.selection.selected[2]);
    window.pill_shift_click(0).unwrap();
    assert_eq!(window.selection.selected, vec![true, true, false, false]);
}

#[test]
fn moving_a_pill_reorders_the_strip_and_the_selection() {
    let mut window = window(3);
    window.pill_move(0, 2).unwrap();
    assert_eq!(window.order(), vec![tab(1), tab(2), tab(0)]);
    assert!(window.check_invariants().is_ok());
}

#[test]
fn a_tile_drop_can_make_a_new_column() {
    let mut window = window(4);
    select(&mut window, &[0, 1, 2, 3]);
    window.group_split().unwrap();
    window
        .apply_tile_drop(tab(0), Drop::NewColumn { at: 2 })
        .unwrap();
    assert_eq!(
        columns(&window),
        vec![vec![tab(2)], vec![tab(1), tab(3)], vec![tab(0)]]
    );
    assert!(window.check_invariants().is_ok());
}

#[test]
fn adding_a_tile_to_a_split_group_keeps_the_invariants() {
    let mut window = window(3);
    select(&mut window, &[0, 1, 2]);
    window.group_split().unwrap();
    let group = window.focused_group().unwrap().id;
    window.add_tile(group, tab(9));
    assert_eq!(
        columns(&window),
        vec![vec![tab(0), tab(2)], vec![tab(1), tab(9)]]
    );
    assert!(window.check_invariants().is_ok());
}

/// What matters of a window: everything but the numbers of its groups, and which pills
/// are selected. The panes are where they are in the columns.
fn looks(window: &Window) -> (Vec<SavedGroup<TabId>>, Vec<Columns>, usize, TabId) {
    let (groups, focused) = window.saved();
    let columns = window.pills.iter();
    let columns = columns.map(|pill| window.groups[pill].layout.columns.clone());
    (groups, columns.collect(), focused, window.focused_tab)
}

#[test]
fn a_window_is_the_same_after_it_was_saved_whatever_was_done_to_it() {
    // The same steps each time, but any kind of them.
    let mut dice = 7_u32;
    let mut roll = |sides: usize| {
        dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (dice >> 16) as usize % sides
    };
    let mut layouts = BTreeSet::new();
    for round in 0..200 {
        let mut window = window(8);
        if round % 2 == 0 {
            // Only a large group has panes to even out.
            select(&mut window, &[0, 1, 2, 3, 4, 5, 6]);
            window.group_split().unwrap();
        }
        for step in 0..16 {
            let pill = roll(window.pills.len());
            let order = window.order();
            let tab_of_it = order[roll(order.len())];
            let direction = [
                FocusDir::Left,
                FocusDir::Right,
                FocusDir::Up,
                FocusDir::Down,
            ];
            let _ = match roll(10) {
                0 => window.group_add_tab(pill),
                1 => window.add_column(Some(tab(100 + step))),
                2 => window.move_tile(direction[roll(4)]),
                3 => window.focus_tab(tab_of_it),
                4 => window.move_to_own_tab(tab_of_it),
                5 => window.group_rename("Tests"),
                6 => window.pill_click(pill),
                7 => window.show_in_new_tile(tab(200 + step)),
                8 => window.tab_close(tab_of_it).map(|_| ()),
                _ => {
                    let id = window.focused_group().unwrap().id;
                    let group = window.groups.get_mut(&id).unwrap();
                    group.layout.widths[0] = Width::Hand(300 + step as i32);
                    let count = group.layout.columns[0].len();
                    group.layout.heights[0] = Heights::Hand(vec![200; count]);
                    normalize(&mut window.groups, id);
                    Ok(())
                }
            };
            window.check_invariants().unwrap();
        }
        let (groups, focused) = window.saved();
        layouts.insert(format!("{groups:?}"));
        let again = Window::restored(groups, focused).expect("a window");
        again.check_invariants().unwrap();
        assert_eq!(looks(&again), looks(&window));
    }
    assert!(layouts.len() > 150, "they were hardly different");
}

/// Closing panes can move another one over, to even out the columns.
#[test]
fn a_pane_that_moved_over_is_in_the_right_place_in_the_order() {
    let mut window = window(6);
    select(&mut window, &[0, 1, 2, 3, 4, 5]);
    window.group_split().unwrap();
    window.tab_close(tab(1)).unwrap();
    window.tab_close(tab(3)).unwrap();
    assert_eq!(columns(&window), [[tab(0), tab(2)], [tab(5), tab(4)]]);
    assert_eq!(window.order(), [0, 2, 5, 4].map(tab));
    // The same when one goes to another group.
    let mut window = super::tests::window(6);
    select(&mut window, &[0, 1, 2, 3, 4]);
    window.group_split().unwrap();
    window.tab_close(tab(1)).unwrap();
    window.focus_tab(tab(3)).unwrap();
    window.group_add_tab(1).unwrap();
    window.check_invariants().unwrap();
    assert_eq!(window.order(), [0, 2, 4, 5, 3].map(tab));
}

#[test]
fn what_does_not_fit_together_gets_its_default() {
    let group = |tabs: &[u64], columns: &[usize]| SavedGroup {
        name: None,
        number: 2,
        tabs: tabs.iter().map(|raw| tab(*raw)).collect(),
        columns: columns.to_vec(),
        heights: vec![Heights::Hand(vec![100]), Heights::Hand(vec![100, -1])],
        widths: vec![Width::Hand(0), Width::Hand(400), Width::Hand(7)],
        focused: 9,
    };
    let restored = |groups: &[SavedGroup<TabId>], focused: usize| {
        let window = Window::restored(groups.to_vec(), focused)?;
        window.check_invariants().unwrap();
        Some(window)
    };
    assert!(restored(&[], 0).is_none());
    assert!(restored(&[group(&[], &[1, 1])], 0).is_none());

    let window = restored(&[group(&[], &[]), group(&[1, 2, 3], &[1, 2])], 5).unwrap();
    let layout = &window.focused_group().unwrap().layout;
    assert_eq!(layout.columns, [vec![tab(1)], vec![tab(2), tab(3)]]);
    assert_eq!(layout.widths, [Width::Default, Width::Hand(400)]);
    assert_eq!(layout.heights, [Heights::Hand(vec![100]), Heights::Default]);
    assert_eq!(window.focused_tab, tab(1), "there is no tenth");

    // Columns that don't hold all the tabs, and two groups with the same number.
    let wrong: [&[usize]; 5] = [&[], &[3], &[1, 1], &[0, 3], &[2, 2]];
    let groups = wrong.iter().enumerate();
    let groups: Vec<_> = groups
        .map(|(at, columns)| {
            group(
                &[at as u64 * 3, at as u64 * 3 + 1, at as u64 * 3 + 2],
                columns,
            )
        })
        .collect();
    let mut window = restored(&groups, 4).unwrap();
    assert_eq!(window.focused_tab, tab(12));
    let numbers = window.groups.values().map(|group| group.number);
    assert_eq!(numbers.collect::<Vec<_>>(), [2, 1, 3, 4, 5]);
    for group in window.groups.values() {
        assert_eq!(column_counts(&group.layout.columns), [2, 1]);
        assert_eq!(group.layout.widths, [Width::Default; 2]);
    }
    // And it goes on from there.
    window.add_standalone(tab(50), None);
    window.group_close().unwrap();
    window.check_invariants().unwrap();
    // A single one has no columns to speak of.
    let window = restored(&[group(&[1], &[4, 4])], 0).unwrap();
    assert_eq!(columns(&window), [[tab(1)]]);
}
