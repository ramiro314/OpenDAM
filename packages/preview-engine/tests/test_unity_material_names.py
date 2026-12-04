"""The import converter's `MI_X` -> `M_X` material fallback against the table the export's
`export::unity::twin_name` is also checked against (`unity-material-names.json`).

`unity_glb.py` runs inside Blender, so it is loaded here with a stand-in `bpy` that only names
the types its annotations mention: `twin_name` reads no Blender data.
"""

from __future__ import annotations

import importlib.util
import json
import sys
import types
from pathlib import Path

TAURI = Path(__file__).resolve().parents[3] / "apps/desktop/src-tauri"
SCRIPT = TAURI / "src/import/unity_glb.py"
TABLE = TAURI / "tests/fixtures/unity-material-names.json"


def load_unity_glb():
    stand_in = types.ModuleType("bpy")
    stand_in.types = types.SimpleNamespace(Image=object, Material=object)
    saved = sys.modules.get("bpy")
    sys.modules["bpy"] = stand_in
    try:
        spec = importlib.util.spec_from_file_location("unity_glb", SCRIPT)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    finally:
        if saved is None:
            del sys.modules["bpy"]
        else:
            sys.modules["bpy"] = saved
    return module


def test_an_mi_slot_falls_back_to_its_m_material_as_the_shared_table_says():
    unity_glb = load_unity_glb()
    cases = json.loads(TABLE.read_text(encoding="utf-8"))["cases"]
    assert cases
    for case in cases:
        twin = case["twin"]
        assert unity_glb.twin_name(case["slot"]) == (twin.lower() if twin else None), case
