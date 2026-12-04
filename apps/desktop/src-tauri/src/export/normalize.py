"""OpenDAM's model normalization (plan game-export C9). The app embeds this script and runs it
with headless Blender, once per model or animation:

    blender -b --factory-startup -P normalize.py -- <job.json> <result.json>

It rewrites the job's FBX to metres, Y up and facing +Z, with its pivot at the bottom centre,
collision meshes dropped and LODs kept, then re-imports what it wrote and reports it. An
animation, which has no mesh to measure, gets the transform recorded for the model it follows
instead, and only when its bones are all that model's (step 4).

The normalization is baked into the data (step 5), never left on a root node: Unity folds an
FBX's single root node into the prefab root, and the game's importer measures a model in that
root's space, so a 0.01 unit scale or a pivot shift on the node would vanish there. Every root is
written with an identity transform, and the report measures the written file as Unity does
(`unity_space`). A `view`
job instead re-imports a normalized FBX and writes it as a GLB, for the Game tab's "Show as
exported": glTF's +Y up and +Z forward are then Unity's, with X mirrored. The
result is `{"ok": true, ...}` or `{"ok": false, "error": "..."}`, and `export::blender` checks
it. Positions are reported in Unity's axes: Blender's (x, y, z) is Unity's (-x, z, -y), since
the FBX is written Y up and -Z forward and Unity mirrors X on import.
"""

import json
import math
import sys
import traceback

import bpy
import numpy as np
from bpy_extras.io_utils import axis_conversion
from io_scene_fbx import parse_fbx
from io_scene_fbx.fbx_utils import RIGHT_HAND_AXES, units_blender_to_fbx_factor
from io_scene_fbx.import_fbx import (
    elem_find_first,
    elem_name_ensure_class,
    elem_props_get_integer,
    elem_props_get_number,
)
from mathutils import Matrix, Vector

# `export::blender::NORMALIZE_VERSION`, which a Rust test keeps equal. Bump both when the
# script's output changes.
VERSION = "opendam-normalize/2"

# Each origin's default facing as a turn about Unity's Y, in degrees, positive clockwise seen
# from above (D13): an Unreal model faces +X, turned to +Z.
ORIGIN_YAW = {"unity": 0, "unreal": -90, "generic": 0}

# Fixed GLB settings for a `view` job: the scene as imported, Y up, its materials' colours, and
# nothing the viewer doesn't show
VIEW = {
    "export_format": "GLB",
    "export_yup": True,
    "export_apply": False,
    "export_animations": False,
    "export_materials": "EXPORT",
    "export_cameras": False,
    "export_lights": False,
    "export_extras": False,
    "use_selection": False,
}

# Object transform properties: a take that keys one on a root object would override the
# normalization, which sits on that object.
OBJECT_TRANSFORMS = {
    "location",
    "rotation_euler",
    "rotation_quaternion",
    "rotation_axis_angle",
    "scale",
    "delta_location",
    "delta_rotation_euler",
    "delta_rotation_quaternion",
    "delta_scale",
}

# Fixed export settings. Unity's import with Scale Factor 1, Convert Units on and Bake Axis
# Conversion off then shows the model in metres, Y up and facing +Z (contract D21). Takes are
# written one NLA strip each, so they keep their source names, not `<Armature>|<Take>`.
EXPORT = {
    "use_selection": False,
    "object_types": {"ARMATURE", "EMPTY", "MESH"},
    "global_scale": 1.0,
    "apply_unit_scale": True,
    "apply_scale_options": "FBX_SCALE_UNITS",
    "axis_forward": "-Z",
    "axis_up": "Y",
    "bake_space_transform": False,
    "use_mesh_modifiers": True,
    "mesh_smooth_type": "FACE",
    "use_tspace": False,
    "use_custom_props": False,
    "add_leaf_bones": False,
    "primary_bone_axis": "Y",
    "secondary_bone_axis": "X",
    "use_armature_deform_only": False,
    "armature_nodetype": "NULL",
    "bake_anim": True,
    "bake_anim_use_all_bones": True,
    "bake_anim_use_nla_strips": True,
    "bake_anim_use_all_actions": False,
    "bake_anim_force_startend_keying": True,
    "bake_anim_step": 1.0,
    "bake_anim_simplify_factor": 1.0,
    # Textures are exported on their own, so the FBX names them without the machine's paths
    "path_mode": "STRIP",
    "embed_textures": False,
    "batch_mode": "OFF",
}


# The exporter's axis conversion, which it puts on every root it writes (`EXPORT` doesn't bake
# the space transform): a root whose world matrix is its inverse is written as identity.
EXPORT_SPACE = axis_conversion(to_forward=EXPORT["axis_forward"], to_up=EXPORT["axis_up"]).to_4x4()

# How far, relatively, a scale's axes may differ and it still counts as uniform
UNIFORM = 1e-6


class Refused(Exception):
    """A job the script won't do, with why."""


def is_collision(name: str, patterns: dict) -> bool:
    """`export::collision::PATTERNS`, as the preview worker's `is_collision` reads it."""
    lower = name.lower()
    return any(lower.startswith(p.lower()) for p in patterns["prefixes"]) or any(
        lower.endswith(s.lower()) for s in patterns["suffixes"]
    )


def load(path: str) -> None:
    """Imports the FBX at `path` into an empty scene, with its units and axes as it states
    them. The empty scene keeps `--factory-startup`'s cube and its `Material` out."""
    bpy.ops.wm.read_homefile(use_empty=True)
    try:
        bpy.ops.import_scene.fbx(filepath=path)
    except RuntimeError as e:
        raise Refused(f"Blender can't import it: {str(e).strip()}") from None


def meshes() -> list:
    return sorted((o for o in bpy.data.objects if o.type == "MESH"), key=lambda o: o.name)


def drop_collision(patterns: dict) -> list[str]:
    """Removes the collision meshes, and the mesh data and materials only they used."""
    dropped = [o for o in meshes() if is_collision(o.name, patterns)]
    names = [o.name for o in dropped]
    for obj in dropped:
        bpy.data.objects.remove(obj)
    for mesh in [m for m in bpy.data.meshes if m.users == 0]:
        bpy.data.meshes.remove(mesh)
    for material in [m for m in bpy.data.materials if m.users == 0]:
        bpy.data.materials.remove(material)
    return names


def slots(objects: list) -> list[str]:
    """The materials of `objects`, each once, in object then slot order."""
    names: list[str] = []
    for obj in objects:
        for slot in obj.material_slots:
            if slot.material is not None and slot.material.name not in names:
                names.append(slot.material.name)
    return names


def add_material(objects: list, name: str) -> str | None:
    """Gives each of `objects` with no material the material `name`, which no other material
    may already hold. Returns `name` when it was added."""
    bare = [o for o in objects if not any(s.material for s in o.material_slots)]
    if not bare:
        return None
    if name in bpy.data.materials:
        raise Refused(f"the material to add, {name}, is already one of its materials")
    material = bpy.data.materials.new(name)
    for obj in bare:
        obj.data.materials.clear()
        obj.data.materials.append(material)
        for polygon in obj.data.polygons:
            polygon.material_index = 0
    return name


def node_tree(path: str) -> tuple[dict, dict, dict]:
    """The FBX's objects by id, and its connections: child id -> parent ids and parent id ->
    child ids."""
    root, _version = parse_fbx.parse(path)
    section = elem_find_first(root, b"Objects")
    objects = {e.props[0]: e for e in (section.elems if section else []) if e.props}
    up: dict = {}
    down: dict = {}
    section = elem_find_first(root, b"Connections")
    for c in section.elems if section else []:
        if c.id == b"C" and len(c.props) >= 3:
            up.setdefault(c.props[1], []).append(c.props[2])
            down.setdefault(c.props[2], []).append(c.props[1])
    return objects, up, down


def stack_names(path: str) -> list[str]:
    """The FBX's take (AnimationStack) names in file order."""
    objects, _up, _down = node_tree(path)
    return [
        elem_name_ensure_class(e, b"AnimStack")
        for e in objects.values()
        if e.id == b"AnimationStack"
    ]


def file_takes(path: str, dropped: set[str]) -> list[str]:
    """The FBX's takes that animate something it keeps, in file order, a name taken twice
    listed twice, read from its node tree as the preview worker's `fbx_facts` reads them: a
    take counts when one of its curve nodes has a keyed curve and drives something, other than
    a `dropped` mesh. Blender's import plays no part, so the round-trip check measures the
    written file against the source file itself."""
    objects, up, down = node_tree(path)

    def kind(oid):
        found = objects.get(oid)
        return found.id if found is not None else None

    def keyed(curve) -> bool:
        key_time = elem_find_first(objects[curve], b"KeyTime")
        return key_time is not None and bool(key_time.props) and len(key_time.props[0]) > 0

    def kept(target) -> bool:
        if kind(target) != b"Model":
            return kind(target) is not None
        return elem_name_ensure_class(objects[target], b"Model") not in dropped

    def drives(node) -> bool:
        targets = [p for p in up.get(node, []) if kind(p) != b"AnimationLayer"]
        curves = [c for c in down.get(node, []) if kind(c) == b"AnimationCurve"]
        return any(kept(t) for t in targets) and any(keyed(c) for c in curves)

    found = []
    for oid, obj in objects.items():
        if obj.id != b"AnimationStack":
            continue
        layers = [c for c in down.get(oid, []) if kind(c) == b"AnimationLayer"]
        nodes = [n for layer in layers for n in down.get(layer, [])]
        if any(kind(n) == b"AnimationCurveNode" and drives(n) for n in nodes):
            found.append(elem_name_ensure_class(obj, b"AnimStack"))
    return found


def animates(action) -> bool:
    return any(
        len(curve.keyframe_points) > 0
        for layer in action.layers
        for strip in layer.strips
        for bag in strip.channelbags
        for curve in bag.fcurves
    )


# What an action animates when it isn't an object, by its slot's ID type
ANIMATED = {"KEY": "shape keys", "MATERIAL": "a material", "CAMERA": "a camera"}


def takes(path: str, dropped: list[str]) -> list[tuple]:
    """The imported takes that animate something, as (object, take, action), sorted by take.
    Blender's importer makes one action per take and animated datablock, named
    `<datablock>|<take>` or `<datablock>|<take>|<layer>`. Step 5 writes each action as a take of
    its own, so a take must be one action on one object: one that animates anything else, more
    than one object, or in more than one layer is refused, and so is an action whose name
    names no object and take, as when Blender cut it at 63 bytes. An action on a `dropped`
    collision mesh goes with it."""
    stacks = set(stack_names(path))
    objects = sorted(bpy.data.objects, key=lambda o: len(o.name), reverse=True)
    found: dict[str, list] = {}
    for action in bpy.data.actions:
        if not animates(action):
            continue
        kinds = {slot.target_id_type for slot in action.slots}
        if kinds != {"OBJECT"}:
            what = ", ".join(sorted(ANIMATED.get(k, k.lower()) for k in kinds))
            raise Refused(f"its animation {action.name} animates {what}, not an object")
        if any(action.name.startswith(name + "|") for name in dropped):
            continue
        owner = next((o for o in objects if action.name.startswith(o.name + "|")), None)
        rest = action.name[len(owner.name) + 1 :] if owner else ""
        take = next((t for t in (rest, rest.rsplit("|", 1)[0]) if t in stacks), None)
        if take is None:
            raise Refused(f"its animation {action.name} can't be matched to an object and a take")
        found.setdefault(take, []).append((owner, action))
    for take, entries in found.items():
        owners = sorted({owner.name for owner, _action in entries})
        if len(owners) > 1:
            raise Refused(f"its take {take} animates more than one object: {', '.join(owners)}")
        if len(entries) > 1:
            raise Refused(f"its take {take} has more than one animation layer")
    return [(entries[0][0], take, entries[0][1]) for take, entries in sorted(found.items())]


def to_unity(v) -> list[float]:
    return [clean(-v[0]), clean(v[2]), clean(-v[1])]


def from_unity(v) -> Vector:
    """Unity's (x, y, z) in Blender's axes: `to_unity` undone."""
    return Vector((-v[0], -v[2], v[1]))


def rotation(yaw: float) -> Matrix:
    """Unity's clockwise yaw, in degrees, as Blender's turn about Z, which is negative."""
    return Matrix.Rotation(math.radians(-yaw), 4, "Z")


def clean(value: float) -> float:
    # Rounded to a micrometre, and never -0.0
    return round(value, 6) + 0.0


def bounds(objects: list, matrix=None) -> tuple[Vector, Vector]:
    """The Blender-axes bounds of `objects`' vertices, each at its bind pose, after `matrix`."""
    matrix = matrix or Matrix.Identity(4)
    low, high = np.full(3, np.inf), np.full(3, -np.inf)
    for obj in objects:
        vertices = obj.data.vertices
        if not vertices:
            continue
        local = np.empty(len(vertices) * 3)
        vertices.foreach_get("co", local)
        world = np.array(matrix @ obj.matrix_world)
        points = local.reshape(-1, 3) @ world[:3, :3].T + world[:3, 3]
        low, high = np.minimum(low, points.min(axis=0)), np.maximum(high, points.max(axis=0))
    if np.isinf(low).any():
        raise Refused("its kept meshes have no vertices")
    return Vector(low.tolist()), Vector(high.tolist())


def unity_bounds(low: Vector, high: Vector) -> dict:
    a, b = to_unity(low), to_unity(high)
    return {"min": [min(x, y) for x, y in zip(a, b)], "max": [max(x, y) for x, y in zip(a, b)]}


def file_space(path: str) -> Matrix:
    """The matrix Blender's import puts on the root nodes of the FBX at `path`: its unit scale
    and its axes, read from its GlobalSettings as `import_fbx` reads them (its
    `global_matrix`, with the import's default `global_scale` of 1)."""
    root, _version = parse_fbx.parse(path)
    props = elem_find_first(elem_find_first(root, b"GlobalSettings"), b"Properties70")
    unit = elem_props_get_number(props, b"UnitScaleFactor", 1.0)
    scale = unit / units_blender_to_fbx_factor(bpy.context.scene)

    def axis(name: bytes, default: int) -> tuple[int, int]:
        return (
            elem_props_get_integer(props, name + b"Axis", default),
            elem_props_get_integer(props, name + b"AxisSign", 1),
        )

    key = (axis(b"Up", 2), axis(b"Front", 1), axis(b"Coord", 0))
    up, forward = {v: k for k, v in RIGHT_HAND_AXES.items()}.get(key, ("Z", "Y"))
    return Matrix.Scale(scale, 4) @ axis_conversion(from_forward=forward, from_up=up).to_4x4()


def unity_space(path: str) -> Matrix:
    """What takes Blender's world space, after `load(path)`, to the space the game's importer
    measures the model in, still in Blender's axes. Unity folds an FBX's single root node into
    the prefab root, so the importer, which measures in the prefab root's space, never sees that
    node's own transform; with several root nodes the prefab root is a new, identity one. Blender
    puts `file_space` and then the node's transform on a root, so its space is `file_space` after
    the root object's world matrix undone."""
    objects, up, _down = node_tree(path)
    roots = [e for oid, e in objects.items() if e.id == b"Model" and 0 in up.get(oid, [])]
    if len(roots) != 1:
        return Matrix.Identity(4)
    name = elem_name_ensure_class(roots[0], b"Model")
    root = bpy.data.objects.get(name)
    if root is None:
        raise Refused(f"Blender didn't import its root node {name} as an object")
    return file_space(path) @ root.matrix_world.inverted()


def report(path: str, patterns: dict) -> dict:
    """What the FBX at `path` holds, re-imported, with its bounds as Unity imports it: in its
    prefab root's space (`unity_space`), so a transform left on a single root node is caught."""
    load(path)
    kept = [o for o in meshes() if not is_collision(o.name, patterns)]
    armatures = [o for o in bpy.data.objects if o.type == "ARMATURE"]
    return {
        "bounds": unity_bounds(*bounds(kept, unity_space(path))) if kept else None,
        "meshes": [o.name for o in kept],
        "slots": slots(kept),
        # Every take written that animates something, a duplicate included
        "takes": sorted(file_takes(path, set())),
        "bones": [b.name for a in armatures for b in a.data.bones],
        "hasMesh": bool(kept),
        "hasArmature": bool(armatures),
    }


def transform_data(obj, matrix: Matrix) -> None:
    """Transforms `obj`'s mesh (its shape keys too) or armature by `matrix`, keeping a mesh's
    faces facing out when the matrix mirrors."""
    if obj.type == "MESH":
        obj.data.transform(matrix, shape_keys=True)
        if matrix.determinant() < 0:
            obj.data.flip_normals()
    elif obj.type == "ARMATURE":
        obj.data.transform(matrix)


def scale_locations(action, factor: float) -> None:
    """Scales every location key of `action`, an object's or its pose bones', by `factor`."""
    for layer in action.layers:
        for strip in layer.strips:
            for bag in strip.channelbags:
                for curve in bag.fcurves:
                    path = curve.data_path
                    if path in ("location", "delta_location") or path.endswith("].location"):
                        for point in curve.keyframe_points:
                            point.co.y *= factor
                            point.handle_left.y *= factor
                            point.handle_right.y *= factor


def bake(roots: list, transform: Matrix, source_takes: list) -> None:
    """Puts `transform` and each root's own transform, its unit scale among them, into the
    data, so every root is written with an identity transform, and every mesh that no take moves
    and that holds no other object too. What changes on disk is only where things sit, never
    how the model looks or plays: in Blender each object keeps its world matrix.

    - A root mesh holding nothing takes its whole world matrix into its vertices.
    - Any other root's scale must be uniform: it is taken out of the root and put into its
      data and everything below it (their data, their offsets and every location key, pose
      bones' included), which keeps each take's motion, since a uniform scale commutes with
      any turn. Then its turn and offset go into its own data and into its children's parent
      inverses, so a child's animated local transform is the same as before.
    - Last, every mesh with no children that no take animates takes its world matrix too."""
    for obj in bpy.data.objects:
        if obj.type in ("MESH", "ARMATURE") and obj.data.users > 1:
            obj.data = obj.data.copy()  # transformed once for each object, not once in all
    animated = {owner.name: [] for owner, _take, _action in source_takes}
    for owner, _take, action in source_takes:
        animated[owner.name].append(action)
    unplaced = EXPORT_SPACE.inverted()

    for root in roots:
        world = transform @ root.matrix_world
        below = list(root.children_recursive)
        if root.type == "MESH" and not below:
            transform_data(root, EXPORT_SPACE @ world)
            root.matrix_world = unplaced
            continue
        location, turn, scale = world.decompose()
        if min(scale) <= 0 or max(scale) - min(scale) > UNIFORM * max(scale):
            shown = ", ".join(f"{v:g}" for v in scale)
            raise Refused(
                f"its root object {root.name} has the scale ({shown}), which isn't uniform and "
                "positive, so it can't be moved into the objects below it"
            )
        factor = scale.x
        for obj in [root, *below]:
            transform_data(obj, Matrix.Scale(factor, 4))
            if obj.type == "ARMATURE":
                for bone in obj.pose.bones:
                    bone.location = bone.location * factor
            for action in animated.get(obj.name, []):
                scale_locations(action, factor)
            if obj is not root:
                obj.location = obj.location * factor
                obj.delta_location = obj.delta_location * factor
                inverse = obj.matrix_parent_inverse.copy()
                inverse.translation = inverse.translation * factor
                obj.matrix_parent_inverse = inverse
        placed = EXPORT_SPACE @ Matrix.Translation(location) @ turn.to_matrix().to_4x4()
        transform_data(root, placed)
        for child in root.children:
            # A bone's child follows the bone, which the armature's data already moved
            if child.parent_type != "BONE":
                child.matrix_parent_inverse = placed @ child.matrix_parent_inverse
        root.matrix_world = unplaced

    bpy.context.view_layer.update()
    for obj in meshes():
        if obj.parent is None or obj.children or obj.name in animated:
            continue
        world = EXPORT_SPACE @ obj.matrix_world
        if world != Matrix.Identity(4):
            transform_data(obj, world)
            obj.matrix_world = unplaced
    bpy.context.view_layer.update()


def normalize(job: dict) -> dict:
    kind = job["kind"]
    if kind not in ("model", "animation"):
        raise Refused(f"normalizing a {kind} isn't built")
    origin = job["originFacing"]
    if origin not in ORIGIN_YAW:
        raise Refused(f"unknown origin {origin}")
    patterns = job["patterns"]

    # Steps 1 and 2: an empty scene, the import, and the collision meshes dropped
    load(job["input"])
    dropped = drop_collision(patterns)
    kept = meshes()
    if kind == "model" and not kept:
        raise Refused("it has no mesh to keep")
    if kind == "animation" and kept:
        raise Refused("it has a mesh to keep, so it exports as a model, not an animation")
    source_slots = slots(kept)
    source_takes = takes(job["input"], dropped)
    if kind == "animation" and not source_takes:
        raise Refused("it has no take that animates something")
    added = add_material(kept, job["addedMaterial"])

    roots = [o for o in bpy.data.objects if o.parent is None]
    for owner, take, action in source_takes:
        if owner in roots and any(
            curve.data_path in OBJECT_TRANSFORMS
            for layer in action.layers
            for strip in layer.strips
            for bag in strip.channelbags
            for curve in bag.fcurves
        ):
            raise Refused(f"its take {take} moves its root object {owner.name}")
    if kind == "model":
        # Step 3: one transform for the whole model, the facing turn then the pivot translation,
        # and the bounds it gives, which the written file must keep
        yaw = (ORIGIN_YAW[origin] + 90 * job["facingQuarterTurns"]) % 360
        low, high = bounds(kept, rotation(yaw))
        shift = Vector((-(low.x + high.x) / 2, -(low.y + high.y) / 2, -low.z))
        intended = unity_bounds(low + shift, high + shift)
        applied = {
            "originFacing": origin,
            "facingQuarterTurns": job["facingQuarterTurns"],
            "yaw": yaw,
            "pivot": to_unity(shift),
        }
    else:
        # Step 4: the transform recorded for the model it follows, baked the same way, so its
        # clips play on that model as it was normalized
        follow = job["follow"]
        bones = [b.name for o in bpy.data.objects if o.type == "ARMATURE" for b in o.data.bones]
        missing = [b for b in bones if b not in set(follow["bones"])]
        if missing:
            raise Refused(f"its bones {', '.join(missing)} aren't bones of the model it follows")
        applied = dict(follow["transform"])
        yaw, shift = applied["yaw"], from_unity(applied["pivot"])
        intended = None
    transform = Matrix.Translation(shift) @ rotation(yaw)

    # Step 5: the transform baked into the data, every root written as identity, then the
    # export, each take as one NLA strip under its source name
    bake(roots, transform, source_takes)
    for owner, take, action in source_takes:
        data = owner.animation_data or owner.animation_data_create()
        data.action = None
        track = data.nla_tracks.new()
        track.name = take
        strip = track.strips.new(take, int(action.frame_range[0]), action)
        strip.name = take
    bpy.ops.export_scene.fbx(filepath=job["output"], **EXPORT)

    # Step 6: the written file, re-imported
    written = report(job["output"], patterns)
    return {
        **written,
        "intended": intended,
        "version": VERSION,
        "blenderVersion": ".".join(map(str, bpy.app.version)),
        "droppedMeshes": dropped,
        "addedMaterial": added,
        "transform": applied,
        "source": {"slots": source_slots, "takes": sorted(file_takes(job["input"], set(dropped)))},
    }


def view(job: dict) -> dict:
    """Writes the normalized FBX at the job's input as a GLB at its output."""
    load(job["input"])
    bpy.ops.export_scene.gltf(filepath=job["output"], **VIEW)
    return {"version": VERSION, "blenderVersion": ".".join(map(str, bpy.app.version))}


def main() -> None:
    job_path, result_path = sys.argv[sys.argv.index("--") + 1 :][:2]
    try:
        with open(job_path, encoding="utf-8") as f:
            job = json.load(f)
        result = {"ok": True, **(view(job) if job["kind"] == "view" else normalize(job))}
    except Refused as e:
        result = {"ok": False, "error": str(e)}
    except Exception as e:
        traceback.print_exc()
        result = {"ok": False, "error": f"the script failed: {type(e).__name__}: {e}"}
    with open(result_path, "w", encoding="utf-8") as f:
        json.dump(result, f, indent=2)


# Blender runs the script as `__main__`; a test loads it under another name to call its parts
if __name__ == "__main__":
    main()
