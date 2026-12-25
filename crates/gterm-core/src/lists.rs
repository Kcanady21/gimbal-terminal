// SPDX-License-Identifier: GPL-3.0-or-later
//! Commands that wait for their turn.
//!
//! What was in the command box when Enter was pressed is one list. Its commands
//! run one after the other. When one of them fails, the rest of its list doesn't
//! run, unless the person wants it to. Lists that were sent apart have nothing
//! to do with each other.

use std::collections::VecDeque;

/// How a command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Well,
    Badly,
    /// The person stopped it with Ctrl+C.
    Stopped,
}

impl Ended {
    /// By its exit code. A shell gives 130 for a program that Ctrl+C ended. None
    /// is one that never said, and is no reason to stop.
    pub fn with(exit: Option<i32>) -> Self {
        match exit {
            Some(0) | None => Self::Well,
            Some(130) => Self::Stopped,
            Some(_) => Self::Badly,
        }
    }
}

#[derive(Debug, Default)]
pub struct Lists {
    /// Each with the number of its list.
    waiting: VecDeque<(u64, String)>,
    /// The one the shell has, until it is back at its prompt.
    sent: Option<(u64, String)>,
    lists: u64,
}

impl Lists {
    /// Add one list, behind those that are waiting. Gives its number.
    pub fn add(&mut self, commands: impl IntoIterator<Item = String>) -> u64 {
        self.lists += 1;
        let list = self.lists;
        self.waiting
            .extend(commands.into_iter().map(|command| (list, command)));
        list
    }

    /// The next command, which the shell gets now.
    pub fn send(&mut self) -> Option<String> {
        let next = self.waiting.pop_front()?;
        let command = next.1.clone();
        self.sent = Some(next);
        Some(command)
    }

    /// Which list the command is in that the shell has.
    pub fn sent_list(&self) -> Option<u64> {
        self.sent.as_ref().map(|(list, _)| *list)
    }

    /// Which list the next command is in.
    pub fn next_list(&self) -> Option<u64> {
        self.waiting.front().map(|(list, _)| *list)
    }

    /// How many are still to come.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// The shell has one of them.
    pub fn is_sent(&self) -> bool {
        self.sent.is_some()
    }

    /// The command whose turn it is: the one the shell has, or else the next.
    /// None when there is nothing left to do.
    pub fn now(&self) -> Option<&str> {
        let now = self.sent.as_ref().or(self.waiting.front());
        now.map(|(_, command)| command.as_str())
    }

    /// What hasn't ended yet, list by list, in the order it's run in.
    pub fn left(&self) -> Vec<(u64, Vec<&str>)> {
        let mut all: Vec<(u64, Vec<&str>)> = Vec::new();
        for (list, command) in self.sent.iter().chain(&self.waiting) {
            match all.last_mut().filter(|(last, _)| last == list) {
                Some((_, commands)) => commands.push(command),
                None => all.push((*list, vec![command])),
            }
        }
        all
    }

    /// The command that was sent has ended. If its list stops there, this is
    /// what is left of it: that command, and the ones after it.
    pub fn ended(&mut self, how: Ended, stop_if_one_fails: bool) -> Vec<String> {
        let Some((list, command)) = self.sent.take() else {
            return Vec::new();
        };
        let goes_on = match how {
            Ended::Well => true,
            Ended::Badly => !stop_if_one_fails,
            Ended::Stopped => false,
        };
        if goes_on {
            return Vec::new();
        }
        let mut left = self.take_rest(list);
        if !left.is_empty() {
            left.insert(0, command);
        }
        left
    }

    /// Ctrl+C after the command that was sent, before the next one: this is
    /// what is left of its list.
    pub fn stop(&mut self) -> Vec<String> {
        let list = self.sent.as_ref().map(|(list, _)| *list);
        list.map_or_else(Vec::new, |list| self.take_rest(list))
    }

    fn take_rest(&mut self, list: u64) -> Vec<String> {
        let waiting = self.waiting.iter();
        let count = waiting.take_while(|(other, _)| *other == list).count();
        let rest = self.waiting.drain(..count);
        rest.map(|(_, command)| command).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lists(all: &[&[&str]]) -> Lists {
        let mut lists = Lists::default();
        for list in all {
            lists.add(list.iter().map(|command| command.to_string()));
        }
        lists
    }

    /// Run them as a shell would, with these endings. Gives what was run, and
    /// what came back.
    fn run(lists: &mut Lists, endings: &[Ended], stop: bool) -> (Vec<String>, Vec<String>) {
        let (mut ran, mut back) = (Vec::new(), Vec::new());
        for how in endings {
            let Some(command) = lists.send() else { break };
            ran.push(command);
            back.extend(lists.ended(*how, stop));
        }
        (ran, back)
    }

    use Ended::{Badly, Stopped, Well};

    #[test]
    fn a_list_that_goes_well_runs_to_its_end() {
        let mut all = lists(&[&["a", "b", "c"]]);
        assert_eq!(all.waiting(), 3);
        let (ran, back) = run(&mut all, &[Well; 5], true);
        assert_eq!(ran, ["a", "b", "c"]);
        assert!(back.is_empty() && all.waiting() == 0);
    }

    #[test]
    fn what_fails_is_left_with_what_comes_after_it() {
        let mut all = lists(&[&["a", "b", "c", "d"], &["other"]]);
        let (ran, back) = run(&mut all, &[Well, Badly, Well], true);
        assert_eq!(ran, ["a", "b", "other"], "the other list still runs");
        assert_eq!(back, ["b", "c", "d"]);
    }

    #[test]
    fn with_the_switch_off_only_ctrl_c_stops_a_list() {
        let mut all = lists(&[&["a", "b", "c", "d"]]);
        let (ran, back) = run(&mut all, &[Badly, Badly, Stopped, Well], false);
        assert_eq!(ran, ["a", "b", "c"]);
        assert_eq!(back, ["c", "d"]);
    }

    #[test]
    fn ctrl_c_between_two_leaves_only_what_has_not_run() {
        let mut all = lists(&[&["a", "b", "c"], &["other"]]);
        assert!(all.stop().is_empty(), "nothing has run yet");
        all.send();
        assert_eq!(all.stop(), ["b", "c"]);
        assert!(all.stop().is_empty());
        // The end of the first one comes after that, and changes nothing.
        assert!(all.ended(Badly, true).is_empty());
        assert_eq!(all.send().as_deref(), Some("other"));
    }

    #[test]
    fn what_has_not_ended_is_told_by_its_list() {
        let mut all = lists(&[&["a", "b", "c"], &["b"]]);
        let left = |all: &Lists| format!("{:?}", all.left());
        all.send();
        assert_eq!(left(&all), r#"[(1, ["a", "b", "c"]), (2, ["b"])]"#);
        all.ended(Well, true);
        all.send();
        assert_eq!(left(&all), r#"[(1, ["b", "c"]), (2, ["b"])]"#);
        all.ended(Badly, true);
        assert_eq!(left(&all), r#"[(2, ["b"])]"#);
        assert_eq!(Lists::default().left(), []);
    }

    #[test]
    fn it_is_somebodys_turn_until_the_last_one_has_ended() {
        let mut all = lists(&[&["a", "b"]]);
        assert_eq!((all.now(), all.is_sent()), (Some("a"), false));
        all.send();
        assert_eq!((all.now(), all.is_sent()), (Some("a"), true));
        all.ended(Well, true);
        assert_eq!((all.now(), all.is_sent()), (Some("b"), false));
        all.send();
        assert_eq!((all.now(), all.waiting()), (Some("b"), 0));
        all.ended(Well, true);
        assert_eq!(all.now(), None);
    }

    #[test]
    fn one_command_by_itself_leaves_nothing() {
        for how in [Badly, Stopped] {
            let mut all = lists(&[&["a"], &["b"]]);
            let (ran, back) = run(&mut all, &[how, Well], true);
            assert_eq!(ran, ["a", "b"]);
            assert!(back.is_empty());
            // Neither does the last one of a list: there is nothing after it.
            let mut all = lists(&[&["a", "b"]]);
            assert!(run(&mut all, &[Well, how], true).1.is_empty());
        }
    }

    #[test]
    fn an_ending_that_belongs_to_nothing_changes_nothing() {
        let mut all = lists(&[&["a", "b"]]);
        assert!(all.ended(Badly, true).is_empty(), "nothing was sent yet");
        assert_eq!(all.send().as_deref(), Some("a"));
        assert!(all.ended(Well, true).is_empty());
        assert!(all.ended(Badly, true).is_empty(), "it has ended already");
        assert_eq!(all.waiting(), 1);
    }

    #[test]
    fn an_exit_code_says_how_it_ended() {
        let how = [Some(0), None, Some(1), Some(130), Some(143), Some(127)].map(Ended::with);
        assert_eq!(how, [Well, Well, Badly, Stopped, Badly, Badly]);
    }
}
