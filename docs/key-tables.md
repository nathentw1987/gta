# Input tables

The native keyboard and mouse layer reads tab-separated tables from `crates/larp-hle/src/`,
compiled in with `include_str!`. Common rules:

- `#` starts a comment line; an empty cell means "none".
- Hashes are 8 upper-case hex digits. An action or context hash is `joaat` of the lower-case name
  (`crate::namehash::joaat`).
- Hash lists are comma-separated, without repeats. Files are ASCII.
- The tests `tables_are_canonical`, `own_contexts_are_known_contexts`,
  `measured_pairs_are_owned_actions` and `measured_sets_without_own_actions_are_inert` (in
  `keymap.rs`) check the format and that the tables agree with each other.
- The tables are versioned data. Each row's ids and hashes are functional facts of the title's input
  system (build 1.0.2.1); no file of the title is included or reproduced in its format. The script
  that extracts them reads files of the author's installed copy and is not in the repository; the
  tests let anyone check a row against the title by its hash.

## keymap_default.tsv: default keys (`keymap.rs`)

One row per action, or stick direction, of the title's player-facing actions, with or without a
default key. 16 positional columns:

| # | Column | Meaning |
|---|---|---|
| 1 | group | Where the row is listed (`OnFoot`, `InVehicle`, `FrontendMenu`, `Other`...) |
| 2 | id | `INPUT_*` name, or `0xHASH` when the name is not used; `:UP`/`:DOWN`/`:LEFT`/`:RIGHT` = the key moves the stick that way |
| 3, 4 | keys | `KEY_*` / `MOUSE_*` names (`crate::inputnames`) |
| 5 | origin | The rule the key came from, see below |
| 6 | pad | The action's pad source in the title's data, `/flags` for a stick axis |
| 7, 8 | — | unused, empty |
| 9 | key origin | Per key: `r` or `g`, one of two public default PC layouts of the engine; `b` both; `0` neither. Two rows share a key without a conflict only when it comes from the same layout in both |
| 10 | own contexts | The title's input contexts that own the action |
| 11 | pad sources | Hashes of the action's named pad sources; rows sharing one are the same pad button |
| 12, 13 | — | unused, empty |
| 14 | pad buttons | The digital pad buttons of all the action's sources |
| 15 | route | Optional. Context hashes (any on) or `!hashes` (none on), or `[KEY:][!]state:armed[;contexts]` (the player's state); the key reaches the action only there (`routes_name_known_contexts` checks the hashes) |
| 16 | prompt route | Optional. `KEY:MARKER[@MS]`: the key reaches this action only while its prompt with that marker is on screen |

How the keys were chosen. Column 5 gives the rule, first match wins:

- `title`: an explicit choice, tested in game.
- `classic` / `pcref`: the same-name action's default key in one of two public default PC layouts
  of the engine (only the action -> key fact is used).
- `stick`: a left-stick action. W/A/S/D follow the stick's direction.
- `role`: an unnamed action with a proven role. It gets the key of that pad button's role.
- `prompt` / `prompt_button`: the key that the title's own prompt for the action shows in game.
- `name`: an action named like one that has a key. It gets the same key.
- `mirror`: the key mirrors the action's pad button. It only counts while that pad mapping is
  active.
- `free`: the first free key of a fixed pool.

A row without keys (origin `-`, or `mouse` for an action only the mouse drives) still names the
action, so the user's file and the key page can give it one; it gets no mapping until then. Two
front-end actions of the online service's menu are written by hash only.

A real conflict is one key on two rows that are on at the same time and are not the same pad
button. The test `default_table_has_no_real_conflict` keeps the table free of them, and
`keymap::conflicts` applies the same rule to any table.

## keymap_contexts.tsv and keymap_pairs.tsv: measured on together (`keymap.rs`)

The author's measurements in test runs, with larp's context and action probes:

- `keymap_contexts.tsv`: sets of contexts on at the same time (one sorted list per line);
- `keymap_pairs.tsv`: pairs of actions that one key press fired in the same frame (`a < b`,
  sorted), every pair measured, also those the own contexts already show.

The conflict rule uses both.

## keymap_context_actions.tsv: input contexts (`inputrules.rs`)

Columns: context hash; name (empty when not used); game group hash; (unused); own actions
(Actions + AllowedActions − DisallowedActions, children not included), in the order of the title's
data.

Every context of the title's control data is listed (508 in build 1.0.2.1), with all its own
actions. A few names are left empty (the online service's feed screens and one that is not a
word); their hashes stay.

## keymap_ui_menu_contexts.tsv: UI menus that free the mouse (`inputrules::ui_menu_context`)

Columns: hash of the UI input context's `ActionContext`; name; `1` (a menu). Lists the simple-menu
input contexts that let the mouse go. The weapon/audio wheels, phone camera, photo mode and map are
not listed.

## keymap_mouse_axes.tsv: mouse on the right stick (`inputrules::mouse_axis_rows`)

Columns: action; mouse axis `X`/`Y`; context hashes; mode. The modes:

- `delta`: the motion;
- `position:<contexts>`: the title reads the stick's position there, so the axis is sent as a
  centred stick;
- `flight`: aircraft pitch and roll in the pilot's seat, with `LARP_NATIVE_FLIGHT_MOUSE`.

The tests `the_mouse_axes_rows_parse` and `mouse_axes_name_known_contexts` check the rows.
