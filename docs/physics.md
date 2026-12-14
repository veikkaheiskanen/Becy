# Physics

Becy uses [Avian 0.8](https://github.com/Jondolf/avian) for 3D and 2D physics. Scenes store small **authoring** components such as `PhysicsBody` and `PhysicsCollider`. At runtime Becy derives the Avian bodies and colliders from them. Avian components are never saved in a scene, and simulation state never leaks into a scene file.

Applies to Becy 1.0.0.

## How simulation runs

- Edit mode does not simulate. Bodies stay where you placed them.
- **Play** and **Simulate** run physics.
- **Pause** stops it. **Step** advances exactly one fixed physics tick.
- **Stop** restores the scene from the state before Play and rebuilds the bodies.

Physics uses the fixed timestep in **Project Settings ▸ Physics**. Gravity and solver substeps live in the scene's **Physics** section, not in the project settings, so each level can have its own gravity.

## Create a physics object

Use **Create ▸ Physics**:

| Entry | Result |
|---|---|
| Rigid Body Cube | Dynamic box body with a fitted box collider |
| Rigid Body Sphere | Dynamic sphere that falls, rolls and bounces |
| Static Floor | Large static box to stand on |
| Character | Capsule with a `Character Body`, ready for WASD and Space |
| Sensor Volume | Invisible trigger that reports overlaps |
| Physics 2D entries | Box 2D, Circle 2D and Ground 2D for the XY plane |

You can also add components by hand. Select an object, choose **Add Component**, and add **Physics Body**, **Physics Collider**, **Physics Material**, **Character Body**, **Physics Joint** or **Physics Ray**.

## Bodies

`Physics Body` makes an object a rigid body. It simulates itself and every collider on it or on child objects that have no body of their own.

| Field | Meaning |
|---|---|
| Body Type | Dynamic, Static or Kinematic |
| Mass | Kilograms; 0 computes mass from the collider volume and density |
| Gravity Scale | Multiplier; 0 floats, negative rises |
| Linear Damping, Angular Damping | Slow movement or spin over time |
| Lock Position, Lock Rotation | Freeze the body on world axes |
| Initial Velocity, Initial Angular Velocity | Motion when the game starts |
| Continuous Collision | Prevent fast bodies from tunnelling through thin geometry |
| Can Sleep | Let a resting body sleep to save CPU |

Initial velocities apply to new bodies only. Changing a body during play does not reset its motion.

## Colliders

`Physics Collider` defines the shape.

| Shape | Notes |
|---|---|
| Box | Size in metres |
| Sphere | Radius |
| Capsule | Upright; length is the straight part between the caps |
| Cylinder | Radius and height |
| Convex Hull | Hull around the object's mesh or its model's meshes; works on dynamic bodies |
| Mesh | Exact triangles; best for static level geometry |
| Convex Decomposition | Mesh split into convex pieces (V-HACD); good for concave dynamic objects |
| Rectangle (2D), Circle (2D) | XY-plane shapes |
| Heightfield | Terrain from a greyscale image; white is high |

Colliders have an offset, a **Sensor** flag, collision reporting, and `layers` / `collides with` masks. Add a collider from **Add Component** or from the component library and Becy fits it to a primitive mesh automatically. For other meshes it starts as a box around the bounds.

Use **Fit to Mesh** in the collider's **☰** menu to refit the chosen shape. It is one undo step. The **Collider tool (C)** lets you drag face, radius and end handles directly in the Scene view; each drag is one undo step.

A collider without a body on itself or an ancestor becomes an implicit static body. Sensors stay standalone, which is how Avian reports overlaps.

## Physics materials

Create a reusable surface with **Asset Browser ▸ right-click ▸ New Physics Material**. The asset is a `.physmat.ron` file with friction, restitution and density. Pick it in a `Physics Material` component's **Asset** field, or set the inline values.

- Friction: 0 is ice, 1 is rubber on concrete.
- Restitution: 0 does not bounce, 1 is perfectly elastic.
- Density: kg/m³, used when the body's mass is 0.

Editing the asset updates every collider that references it.

## Characters

`Character Body` is a kinematic move-and-slide controller.

| Field | Meaning |
|---|---|
| Move Speed, Jump Speed | Metres per second |
| Gravity | Downward acceleration |
| Max Slope Degrees | Steepest walkable slope |
| Player Input | Read WASD/arrows and Space relative to the active game camera |

Leave **Player Input** off to drive the character from a script:

```rust
use becy_runtime::physics::CharacterBody;
use bevy::prelude::*;

fn walk(mut characters: Query<&mut CharacterBody>) {
    for mut body in &mut characters {
        body.input = Vec3::X;
        body.jump = body.grounded;
    }
}
```

Read `velocity` and `grounded` to drive animation or effects. Parented characters move in world space and convert back to the parent's space.

## Joints

`Physics Joint` connects one body to another body, or to a fixed point in the world.

| Type | Use |
|---|---|
| Fixed | Glue two bodies together |
| Hinge | Doors and wheels; optional angle limits |
| Ball | Pendulums and shoulders; optional swing limit |
| Slider | Drawers and pistons; optional distance limits |
| Distance | Ropes; keeps the anchors between a minimum and maximum distance |

Set **Connected** to another scene object, or leave it empty to pin to the world. The **Anchor** is in the object's local space. Joints also support compliance, motors (velocity or position), break force and break torque.

Joints are created when gameplay starts from the poses you placed. Editing a joint during play rebuilds it. If the joint cannot be built, Becy reports it in the Console.

## Sensors, messages and rays

- A sensor collider reports `CollisionStart` and `CollisionEnd` messages and does not block bodies.
- A non-sensor collider can also report collisions when **Report Collisions** is on.
- `Physics Ray` casts from the object each physics step. Read Avian's `RayHits` component on the same entity.

## Layers and the collision matrix

**Project Settings ▸ Physics** names up to 32 layers and edits a layer collision matrix. A collider's layer mask is then limited by that matrix. Layer fields in the Inspector show named checkboxes instead of raw bits.

## 2D physics

Turn on **2D Mode** in **Project Settings ▸ Physics**, or add the `Physics2D` component to one body. 2D bodies move in the XY plane and rotate around Z. Use Rectangle and Circle colliders, and the **Physics 2D** Create entries. Characters move left and right and jump.

## Terrain

**Create ▸ 3D Object ▸ Terrain** adds a heightmap mesh and a matching heightfield collider. Pick a greyscale texture in **Terrain ▸ Heightmap**, then set size, height and resolution. The mesh and collider stay in step.

## Debug view

Open the view menu (👁) and choose **Physics**:

- Show colliders
- Show rigid bodies (sleeping bodies are dimmed)
- Show contacts
- Show rays
- Show joints
- Show bounds (AABB)
- Also in game view

Selected objects' colliders are outlined in green even when the debug view is off.

## Limitations

- Cross-platform physics results can differ slightly between CPUs and platforms because Avian uses floating-point simulation.
- A mesh collider is hollow; use it for static geometry, not for dynamic bodies.
- Convex decomposition and mesh colliders wait until the mesh (or heightmap) has loaded; the object shows a pending state.
- Editing a joint during Play rebuilds it. This is deliberate.
- 2D physics supports rectangles, circles and characters; it is not a full separate 2D engine feature set.

## Related

- [Scene editor](scene-editor.md)
- [Entities and components](entities-and-components.md)
- [Materials and rendering](materials-and-rendering.md)
- [Rust scripting](rust-scripting.md)
- [Navigation and AI](navigation-and-ai.md)
