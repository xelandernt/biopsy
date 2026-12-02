import sys
from importlib.machinery import EXTENSION_SUFFIXES

import biopsy


def test_import_loads_native_extension() -> None:
    origin = sys.modules[f"{biopsy.__name__}._native"].__file__
    assert origin is not None
    assert origin.endswith(tuple(EXTENSION_SUFFIXES))
