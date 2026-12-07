# Controls

Every key binding of the client. `?` shows the same list in the game (`KEY_HELP` in `crates/client/src/controls.rs`). Ctrl and Cmd are the same key here, so macOS shortcuts on Ctrl and a digit do not get in the way.

## Camera

| Key | Action |
| --- | --- |
| W A S D, arrows, screen edges | Pan |
| Mouse wheel | Zoom towards the cursor |
| C | Centre on the commander; the all-seeing spectator goes through each player's in turn |
| F | Centre on the selection |
| J | Centre on the last under-attack alert |
| Alt + 0–9 | Go to a camera bookmark |
| Ctrl + Alt + 0–9 | Set a camera bookmark: position and zoom |

## Selection

| Key | Action |
| --- | --- |
| Left-click, left-drag | Select a unit or structure, or every unit in the box (structures if the box holds no units) |
| Shift + click or drag | Add to the selection |
| Double-click, Ctrl + click | Select every unit of the clicked unit's type and owner that is on screen |
| Ctrl + 0–9 | Make the selection control group 0–9 |
| Shift + 0–9 | Add the selection to the group |
| 0–9 | Select the group; a second press within 0.4 s also centres the camera on it. Dead members drop out |
| Comma | Select the next idle engineer and centre the camera on it |
| Shift + comma | Select every idle engineer |

An idle engineer has no jobs and is standing still. The commander is not counted. In play, the top bar shows how many there are.

## Orders

| Key | Action |
| --- | --- |
| Right-click | The order that fits what is under the cursor: move, attack, guard an own unit or structure, reclaim a wreck, repair or help build, or set a factory's rally point. The order goes when the button comes up |
| Right-drag | Move, attack-move or patrol to where the drag started, with the formation facing the way of the drag. The slots show while dragging |
| Q, or Ctrl + right-click | Attack-move |
| P | Patrol between the units and the point; with Shift, add a point to the patrol |
| G | Guard the unit or structure of your own that is clicked |
| R | Area reclaim round the point |
| T | Reclaim patrol to the point |
| Shift | Queue move, attack-move and patrol waypoints after the current ones, queue engineer jobs, and keep placing a structure |
| Escape | Disarm Q, P, G, R or T; stop placing; hide the key help |
| H | Stop the selected units, which ends their waypoints, patrol and guard. Selected finished structures halt their upgrade, or drop the unit their factory is building |
| Delete, Backspace | Cancel the selected unfinished sites, with a refund |

The selected units' waypoints still to come show as a path coloured by order: green for a move, amber for an attack-move and violet for a patrol, whose loop is closed. Guards show a blue line to what they guard.

## Game

| Key | Action |
| --- | --- |
| Space | Pause |
| + and - | Game speed: 0.5×, 1×, 2×, 4×, 8× |
| . | One tick, while paused |
| F6, F9 | Quicksave, quickload |
| F1, F2, F3 | Debug overlays: blocked cells, sectors, flow field |
| F4 | Debug HUD |
| F5 | Coverage map in place of the fog |
| V | Next viewpoint (spectator) |
| M | Sound off and on |
| PageUp, PageDown | Master volume up or down by 10% |
| ? | Key help |
| [ and ], Home, End | In a replay: seek 30 s, restart, skip to the end |
