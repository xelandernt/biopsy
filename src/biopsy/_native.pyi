from pathlib import Path
from typing import TypeAlias

_Location: TypeAlias = tuple[str, int, str]
_ReviewLocation: TypeAlias = tuple[str, int]

def discover_python_files(
    root: Path, respect_gitignore: bool
) -> list[tuple[str, str | None]]: ...

class ScanSession:
    def __init__(
        self, min_similarity: int = 100, *, review: str | None = None
    ) -> None: ...
    def add_file(self, path: str, source: str) -> list[tuple[int, str]]: ...
    def check_file(
        self,
        path: str,
        source: str,
        similarity: bool,
        module_size: bool,
        complexity: bool,
        protocol_module: tuple[str, bool] | None = None,
    ) -> tuple[list[tuple[int, str]], int | None, list[tuple[int, str, int]]]: ...
    def protocol_findings(
        self, structural: bool, stdlib: str
    ) -> list[tuple[str, int, str, str, tuple[str, int] | None]]: ...
    def review_findings(self) -> list[tuple[_ReviewLocation, str, _ReviewLocation]]: ...
    def groups(self) -> list[list[_Location]]: ...
    def similarity_search(self) -> tuple[list[list[_Location]], SimilaritySearch]: ...

class SimilaritySearch:
    def next_batch(self) -> list[tuple[int, int, int]] | None: ...
