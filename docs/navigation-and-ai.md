# Navigation and AI

Becy bakes a walkable grid from the scene's meshes, finds paths on it, and moves agents along them. A small AI controller adds patrol, sight, chase and attack behaviour. Nav data is runtime data and is never saved in a scene.

Applies to Becy 1.0.0.

## Bake a navigation mesh

1. Use **Create ▸ Navigation ▸ Nav Mesh Surface**.
2. Place and scale the surface so its box covers the walkable level.
3. Select it and press **Bake** in the component header. Bake statistics go to the Console.
4. Turn on **Show nav mesh** in the view menu (👁) to inspect the result.

With **Show nav mesh** on, a surface with no data bakes automatically, and edits to the surface re-bake it. **Bake On Start** bakes when the game starts.

### Surface settings

| Field | Meaning |
|---|---|
| Size | Bake box, centred on the object |
| Cell Size | Grid resolution in metres. Smaller is more precise and slower |
| Agent Radius | Cells closer than this to a wall or edge are removed |
| Agent Height | Minimum head room |
| Max Slope Degrees | Steepest walkable slope |
| Step Height | Highest step the agent can climb |
| Bake On Start | Bake when gameplay starts |

Baking reads triangles from scene meshes, including model instances. It skips `Nav Ignore` objects, agents, characters, non-static physics bodies and particle meshes. It works without physics colliders: it bakes what you see.

## Pathfinding

The baked `NavMesh` stores walkable heights, connected regions, costs and dynamic blocks. Path queries use A* on eight directions, no corner cutting, a step limit and string pulling. A path never cuts a corner through a wall, and smoothing never crosses a costlier area.

Live queries available to code:

- `find_path(from, to)`: a smoothed path, or `None` when the goal is unreachable.
- `line_of_sight(a, b)`: whether the walkable grid is clear between two points.
- `sample_height(p)`: the walkable height at a point.
- `nearest_walkable(p)`: the closest walkable cell.

Agents snap a start or goal up to 1.5 m to the nearest walkable cell.

## Agents

**Create ▸ Navigation ▸ Agent** adds a capsule with `Nav Agent` and `Nav Agent State`.

| Field | Meaning |
|---|---|
| Speed | Metres per second |
| Turn Speed | Degrees per second; 0 does not rotate |
| Stopping Distance | Stop this close to the destination |
| Base Offset | Height of the object's origin above the ground |
| Avoidance Radius | Keep this far from other agents; 0 disables avoidance |

Set a destination from a script:

```rust
use becy_runtime::navigation::{NavAgentState, NavStatus};
use bevy::prelude::*;

fn send_agent(mut agents: Query<&mut NavAgentState>, target: Vec3) {
    for mut agent in &mut agents {
        agent.set_destination(target);
        if agent.status == NavStatus::Unreachable {
            // Pick another destination or show a message.
        }
    }
}
```

Status is `Idle`, `Moving`, `Arrived` or `Unreachable`. A `Character Body` agent is steered through its `input`, so physics does the movement. Agents should be root objects.

## Patrol routes and AI

**Create ▸ Navigation ▸ Enemy AI** creates an agent with a controller and a three-waypoint patrol route. **Waypoint** creates a standalone point.

### Patrol Route

| Field | Meaning |
|---|---|
| Waypoints | Scene objects, picked with `ObjectRef` |
| Ping Pong | Go back and forth instead of looping |
| Wait | Seconds to wait at each waypoint |

### AI Controller

| Field | Meaning |
|---|---|
| Target Tag | Objects with this `Tags` value are targets; default `player` |
| Detection Radius | How far the AI can notice a target |
| Field Of View | Degrees; 360 sees all around |
| Lose Radius | Give up beyond this distance |
| Forget After | Seconds without sight before giving up |
| Attack Range | Distance at which the AI attacks |
| Attack Cooldown | Seconds between attacks |
| Chase Speed | Speed multiplier while chasing |

The brain runs a fixed loop:

1. Start on patrol, or idle at the spawn point.
2. Notice the nearest target with the tag inside detection radius, field of view and line of sight across the nav grid. Walls block sight.
3. Chase the last seen position.
4. Attack inside attack range, respecting the cooldown.
5. Lose the target beyond `lose_radius` or after `forget_after` seconds unseen, then return to patrol or spawn.

`AiState` exposes the current mode (`Idle`, `Patrol`, `Chase`, `Attack`, `Return`), the target and a human-readable `decision` string. Game code reads `AiEvent` messages:

- `Spotted { ai, target }`
- `Lost { ai }`
- `Attack { ai, target }`

Use these for barks, music changes, damage or UI.

## Obstacles, links and areas

| Component | Use |
|---|---|
| Nav Obstacle | Blocks cells under a moving object at runtime without re-baking; agents re-plan around it |
| Nav Link | An off-mesh connection from this object to an end offset (jump, ladder, teleporter). Can be one-way, with extra cost |
| Nav Area | A box that makes walking more expensive (cost multiplier) or completely blocked |
| Nav Ignore | Leave this object and its children out of baking |

Obstacles, costs and blocks update live. A door can open by moving or disabling its obstacle; an agent that was blocked re-plans.

## Multi-level navigation

The grid stacks walkable levels, up to eight per column. A bridge over a road or a floor above another floor is supported. Paths stay on their level and change level on ramps and stairs. A floor counts only if the first surface above it faces down, so the inside of a solid is not walkable.

## Debug view

Open the view menu (👁) and choose **Navigation**:

- **Show nav mesh**: a translucent walkable overlay, one colour per connected region.
- **Show paths & routes**: selected agents' radii, current paths with corners, and patrol routes.
- **Show AI senses & state**: detection, lose and attack radii, field-of-view lines, a line to the current target, and the mode and decision above each AI.

The overlay is only in the Scene view, never in the game view.

## Limitations

- Navigation is a 2.5D grid, not a polygon nav mesh. Narrow gaps need a smaller cell size.
- Up to eight walkable levels are supported per column.
- Agents should be root objects. Parenting an agent can break height and path assumptions.
- The built-in AI is a fixed patrol / chase / attack brain. Build behaviour trees or utility AI in game code from `NavAgentState`, `AiState` and `AiEvent`.
- Baking reads meshes, not physics colliders. Hide or mark decorative collision meshes with `Nav Ignore` if they should not affect navigation.
- Dynamic obstacles block cells but do not change the baked surface. Re-bake after permanent level changes.

## Related

- [Physics](physics.md)
- [Scene editor](scene-editor.md)
- [Prefabs](prefabs.md)
- [Rust scripting](rust-scripting.md)
- [Debugging and profiling](debugging-and-profiling.md)
