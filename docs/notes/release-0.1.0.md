# Gimbal Terminal 0.1.0, the first release (Dec 25, 2026)

Tag `v0.1.0` at `abf0200`, gimbal-nix main = stable = `2474431`, package cache `6a23d71`. With it Gimbal Manager 0.79.2
(`049f968`).

Kyle: "We don't need to replace ghostty right now, we just need to release the current version, add it to the app
launcher, and set it as the default terminal for now so I can test it. Ghostty stays until I'm comfortable with
the new terminal."

## What's in it

M1 to M5 (`M1.md` to `M5.md`), and two commits after them:

- `e0e424d`: panes come back where they were after one was closed.
- `60f00fb`: letters keep their top row. See below. `cd5451f`: two tests that could fail at random.

## How it is the default terminal

All of it is in gimbal-nix, `desktop/terminal.nix`. This app only has to be installed.

- **One setting:** `xdg-terminals.list`, the desktops' common one. Gimbal Terminal is first in it, Ghostty second.
  A person's own `~/.config/xdg-terminals.list` wins, and counts at once.
- **Alt+T** is `gimbal-session app -- xdg-terminal-exec`. Started by Mango itself, the terminal would be part of
  Mango's own service, and systemd ends that when a program in it runs out of memory: one hungry command would
  log the person out. Both steps together take about 10 ms.
- **`$TERMINAL`** is `xdg-terminal-exec` as well, for Noctalia's launcher. GTK apps look for that program by
  themselves. "Show details" on a snapshot's notification and Maya's setup ask it, too.
- **A command that takes too much memory ends alone.** All windows are one process with every shell below it, in
  one systemd scope, and systemd would end the whole scope. `OOMPolicy=continue` stops that.
- **Settings → Keyboard shortcuts** (Gimbal Manager 0.79.2) has "Open a terminal" for the default one, and "Open
  Ghostty", which has no key yet.

## Found on the way

1. **Letters lost their top row** at 100%, in the output and in the box: T, E, F and I had no bar, and 0 was open at
   the top. FreeType's hinting makes this font's capitals 13 pixels high, but GTK 4.24.1 goes by the 11.8 they
   have without it, for the picture it keeps of a letter and for what it paints anew. Every GTK app has this
   (Gimbal Text, too **[observed]**). Here, letters are drawn without hinting now (`look::whole_letters`). They were
   like that since M1: I had only looked at pictures that were made smaller. `live-tools/scenes/looks-letters.sh`
   and `looks-letters-text.sh` show them, also in Ghostty.
2. **"ttttt" in a new tab.** Ctrl+Shift+T opens the tab with T still down. Gimbal's hold-a-key service lets go of the
   keyboard then, and if T came up at that moment, the app never heard of it. Mended in Gimbal Manager 0.79.2
   (its `docs/notes/accents-lost-release.md`). My private display doesn't have that service, so it had never
   shown.
3. **Two tests could fail at random,** when a job's number ended in 50, and when a frame came late.
4. **The installed program's process is called `.gimbal-termina`,** so `pgrep gimbal-terminal` doesn't find it.

## Checked **[observed]**

- **`scripts/check.sh` passed twice in a row,** 580 tests: 171 in `gterm-core`, 133 in `gterm-engine`, 276 in
  `gterm-ui`. New: `a_letter_has_its_top_row` draws a T and measures its bar. Without the change 0.24 of a pixel is
  left of it.
- **A login on a virtual Gimbal OS,** with keys typed into its keyboard: gimbal-nix's `checks/default-terminal.nix`,
  which now runs before every release and every weekly update. Alt+T, a scope of its own, a hungry command that ends
  alone, the launcher, programs that need a terminal from the launcher and from a GTK app, Ghostty as the person's
  choice, new tabs, and the tabs after logging out and in.
- **Once, by hand, in the same virtual machine:** a notification in the real Noctalia and a click on it, which brings
  the terminal back from another workspace; `sudo` with a password; `htop`; holding a key (alternatives in the
  box, repeated letters in a program); a crash; logging out with the terminal open (1.2 s).
- **134 new tabs** with T held for 3 to 100 ms: "tttt" in 9 with the old hold-a-key service, in none with the new one.

- **Kyle's whole system** built with it, and all 27 gimbal-nix checks passed. With a copy of Kyle's own shortcuts,
  Alt+T is the new one, and what Kyle had changed stays.
- **As fast as before:** a full 200x60 screen that changes completely in 2.2 to 2.3 ms, the shell after 0.13 to
  0.17 s, 65 MB for one window. Measured in turns with M5's package.

This settles two points of M5's list: the notification with Noctalia, and logging out and in.

## What the next part should know

- **One group for all terminals.** When memory gets so short that `systemd-oomd` steps in, it ends a whole scope,
  and that is every terminal and all that runs in them. Ghostty has a scope for each tab. The same here would be a
  scope for each shell, made when it starts.
- **Dropping a file on the terminal** does nothing yet. Ghostty writes its path.
- **The icon** is still the placeholder: dark on dark in the launcher and on the dock, as Gimbal Text's is.
- **Hinting can come back** when GTK makes the letter's picture as high as the hinted letter is.
  `a_letter_has_its_top_row` can be tried with it then.

## Needs Kyle's hands

- a day with it, on the real screen: does the text look right beside Ghostty's?
- a coding agent that asks for you while you are somewhere else;
- the lists in `M1.md` to `M5.md` that are still open.
