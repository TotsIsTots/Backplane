# Board checks

After each DRC of a board the hub checks a few things DRC does not look for, with nothing to set up. They read what to check off the
board file itself, at every run, so they follow the board as it is saved. The findings are in the Checks list as "Board checks" (source
`layout`), on the desktop and the phones, and "Fix with agent" takes them like any other. Code: `native/host/src/kicad/formal/derive.rs`.

## What is checked

| check | what it looks for | default limit |
|---|---|---|
| `decap` | a part's supply pin with no capacitor to ground near it, along the copper (not in a straight line) | 10 mm |
| `return` | a differential pair with no ground or supply plane on the layer next to it, or crossing from one plane to another | 3 mm in all; any split |
| `stitch` | a pair's via that changes ground plane with no ground via or through pad beside it | 3 mm |
| `skew` | the two sides of a pair differing in length between the same two parts | 3.8 mm (USB 2.0) |
| `supply` | a supply's copper too narrow for the currents its parts draw, all at once | the declared currents |

The first four need no input. A board file does not say what a part draws, so `supply` waits for currents: until there are some, one note
says which supplies could be checked. An agent can fill them in from the datasheets.

Findings are warnings. The limits are common practice, not the part's datasheet, and the hub takes nets for supplies and pairs by their
pin types and names. What could not be checked (zones not filled, a net not routed yet) is a note in the list.

## Settings

Lines in `<board>.kicad_formal`, a text file beside `<board>.kicad_pcb`. The file is optional. Lengths are in millimetres, `#` starts a
comment, and nets may be named without their sheet (`+3V3` for `/Power/+3V3`) when only one is called so.

```text
load U3 +3V3 250          # U3 draws up to 250 mA from +3V3
source +3V3 U1.2          # where +3V3 is fed, when no pad on it is a power output
limit decap 4             # decap, return, stitch or skew
auto off decap U7         # not this part (or net); without a name, not this check; `auto off` alone, none
```

The same file holds the hand-written rules of the proved checks (`moat`, `creep`, `loop`, ...), which stay errors in a list of their own,
"Proved invariants": `formal/lean-eda/README.md` and `extract.rs` have them.

## What the numbers rest on

- A distance through a plane is a straight line, so the true way is at least as long as the one reported.
- Track and via currents are IPC-2221 for 1 oz copper and a 10 °C rise; inner tracks count half. A board with thinner copper carries less.
  A plane counts as 20 A between any two points: necks inside a zone are not seen.
- The return path is looked at every 0.1 mm along the middle of the track.
- Pads are their bounding rectangles and arcs two chords.

## Setting the limits by real boards

`BOARD_CHECKS=<folder> scripts/cargo-q test --offline --bin backplane-hub boards_of_a_folder -- --nocapture` (in `native/host`) prints
what the checks say of every `.kicad_pcb` in a folder.
