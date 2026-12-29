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

An idle engineer has no jobs and is standing still. The commander is not counted. In play, the top bar shows how many there are while any is idle.

## Orders

| Key | Action |
| --- | --- |
| Right-click | The order that fits what is under the cursor: move, attack, guard an own unit or structure, reclaim a wreck, repair or help build, or set a factory's rally point. The order goes when the button comes up |
| Right-drag | Move, attack-move or patrol to where the drag started, with the formation facing the way of the drag. The slots show while dragging |
| Q, or Ctrl + right-click | Attack-move |
| Alt + right-click | Lattice: march to the point on foot, instead of by rail |
| P | Patrol between the units and the point; with Shift, add a point to the patrol |
| G | Guard the unit or structure of your own that is clicked |
| R | Area reclaim round the point |
| T | Reclaim patrol to the point |
| Right-click an own transport | With land units selected: they board it, or, if it has a ferry route, go to the route's pick-up point to wait for it. With Shift, the load goes after the transport's other jobs |
| Right-click the ground | With loaded transports selected: they set their passengers down round the point; with Shift, after their other jobs. A right-drag moves them without unloading |
| U | Unload at the point, for transports loaded or not yet loaded; with Shift, after their other jobs |
| E | Ferry route: the next right-click sets the pick-up point and the one after it the drop-off. The transports carry units sent to the pick-up point across, without end |
| Shift | Queue move, attack-move and patrol waypoints after the current ones, queue engineer jobs, and keep placing a structure |
| Escape | Disarm Q, P, G, R, T, U or E; stop placing; hide the key help |
| H | Stop the selected units, which ends their waypoints, patrol and guard. Selected finished structures halt their upgrade, or drop the unit their factory is building |
| Delete, Backspace | Cancel the selected unfinished sites, with a refund; also a finished siege walker site that waits for a unit slot |
| X | Brood: fuse the selected units, four of a type into one of the next tier, or 40 T3 land units into a colossus. Units left over are left alone. The Fuse button does the same |
| B | Bastion: step the power grid's focus through balanced, factories, shields, and guns, whatever is selected. A click on the grid button in the top bar does the same |

The grid button shows the focus and the share of its full bonus reached in the last tick; balanced, it shows the shares of factories, shields, and guns. Its tooltip shows the surplus energy, how much of it the grid spends, and what each bonus gives.

Nests show an auto-fuse button at the end of their panel: a left-click steps it from off to T2, T3 and colossi, and a right-click steps it back. The selection panel counts the units that gather to fuse and those fusing.

For a Lattice player, plain lines on the ground show the player's track: a pale line for track linked to a hub, and a red one for track that is not. A white ring is a unit riding. While a structure of the network is being placed, lines show the track and junctions that would come with it. A selected factory shows its run of one type and the speed that gives, an unlinked extractor says that it pays nothing, and a railway gun shows how far it is deployed.

The selected units' waypoints still to come show as a path coloured by order: green for a move, amber for an attack-move and violet for a patrol, whose loop is closed. Guards show a blue line to what they guard. Selected transports show their jobs: a lime ring where they load, a yellow ring where they unload, and a pink line for a ferry route, with a double ring at the drop-off. The selection panel counts the passengers aboard. A factory whose rally point is within 50 m of a ferry's pick-up point sends the units it builds to that ferry.

## Game

| Key | Action |
| --- | --- |
| Space | Pause |
| + and - | Game speed: 0.5×, 1×, 2×, 4×, 8× |
| . | One tick, while paused |
| F6, F9 | Quicksave, quickload |
| F1, F2, F3 | Debug overlays: blocked cells, sectors, flow field |
| F4 | Debug HUD: off, a summary of each player, then detail with timings and counts. Spectating starts with the summary, play with it off |
| F5 | Coverage map in place of the fog |
| V | Next viewpoint (spectator) |
| M | Sound off and on |
| PageUp, PageDown | Master volume up or down by 10% |
| ? | Key help |
| [ and ], Home, End | In a replay: seek 30 s, restart, skip to the end |
