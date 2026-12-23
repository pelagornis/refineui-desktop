#!/usr/bin/env python3
"""Generate llms.txt from the public Rust code graph.

The generator builds a graph of crate files and `pub use` edges, then walks
that graph for the public types listed in llms.txt.

  python3 scripts/gen_llms.py
  python3 scripts/gen_llms.py --check
"""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "llms.txt"
SRC = ROOT / "crates/refineui/src"
PUB_ITEM = re.compile(r"(?m)^pub (?:struct|enum)\s+(\w+)\b")
PUB_USE_GLOB = re.compile(r"(?m)^pub use (\w+)::\*;")
PUB_USE_LIST = re.compile(r"(?m)^pub use (\w+)::\{([^}]+)\};")


class CodeGraph:
    """Module files contain public types. Kit entries are reached through re-export edges."""

    def __init__(self) -> None:
        self.nodes: dict[str, dict] = {}
        self.edges: list[tuple[str, str, str]] = []

    def add(self, node_id: str, **attrs: object) -> None:
        self.nodes[node_id] = attrs

    def link(self, source: str, relation: str, target: str) -> None:
        self.edges.append((source, relation, target))

    def contained(self, file_id: str) -> list[str]:
        return [
            str(self.nodes[target]["name"])
            for source, relation, target in self.edges
            if source == file_id and relation == "contains" and target in self.nodes
        ]

    def reexports(self) -> list[dict]:
        return [
            self.nodes[target]
            for source, relation, target in self.edges
            if source == "components" and relation == "reexports" and target in self.nodes
        ]

    def files(self, layer: str) -> list[dict]:
        return [
            node
            for node in self.nodes.values()
            if node.get("kind") == "file" and node.get("layer") == layer
        ]


def rel(path: Path) -> str:
    return path.relative_to(ROOT).as_posix()


def module_file(folder: Path, module: str) -> Path:
    file_path = folder / f"{module}.rs"
    if file_path.exists():
        return file_path
    return folder / module / "mod.rs"


def add_types(graph: CodeGraph, path: Path, layer: str) -> str:
    file_id = rel(path)
    if file_id not in graph.nodes:
        graph.add(file_id, kind="file", path=file_id, layer=layer)
        if path.exists():
            for name in PUB_ITEM.findall(path.read_text()):
                node_id = f"{file_id}::{name}"
                if node_id in graph.nodes:
                    continue
                graph.add(node_id, kind="type", name=name, path=file_id)
                graph.link(file_id, "contains", node_id)
    return file_id


def build_graph() -> CodeGraph:
    graph = CodeGraph()
    mod_path = SRC / "components/mod.rs"
    graph.add("components", kind="module", path=rel(mod_path))
    mod = mod_path.read_text()
    folder = SRC / "components"
    order = 0
    for module in PUB_USE_GLOB.findall(mod):
        path = module_file(folder, module)
        file_id = add_types(graph, path, "kit")
        export_id = f"export::{module}"
        graph.add(export_id, kind="reexport", module=module, path=file_id, names=None, order=order)
        graph.link("components", "reexports", export_id)
        graph.link(export_id, "defined_in", file_id)
        order += 1
    for module, body in PUB_USE_LIST.findall(mod):
        path = module_file(folder, module)
        file_id = add_types(graph, path, "kit")
        wanted = [
            part.strip().split(" as ")[-1]
            for part in body.split(",")
            if part.strip() and not part.strip().startswith("self")
        ]
        export_id = f"export::{module}"
        graph.add(export_id, kind="reexport", module=module, path=file_id, names=wanted, order=order)
        graph.link("components", "reexports", export_id)
        graph.link(export_id, "defined_in", file_id)
        order += 1
    for layer in ("shell", "workspace"):
        for path in sorted((SRC / layer).rglob("*.rs")):
            if path.name == "mod.rs":
                continue
            add_types(graph, path, layer)
    return graph


def collect_components(graph: CodeGraph) -> dict[str, list[str]]:
    found: dict[str, list[str]] = {}
    for export in graph.reexports():
        path = str(export["path"])
        names = graph.contained(path)
        wanted = export.get("names")
        if wanted is not None:
            allowed = set(wanted)
            names = [name for name in names if name in allowed]
        if names:
            found[path] = names
    return found


def collect_layer(graph: CodeGraph, layer: str) -> dict[str, list[str]]:
    found: dict[str, list[str]] = {}
    for file_node in graph.files(layer):
        path = str(file_node["path"])
        names = graph.contained(path)
        if names:
            found[path] = names
    return found


def render(components: dict[str, list[str]], shell: dict[str, list[str]], workspace: dict[str, list[str]]) -> str:
    lines = [
        "# RefineUI GPUI",
        "",
        "> Desktop-native RefineUI design system on GPUI. Visual identity follows RefineUI tokens. APIs and layout are desktop-owned: keyboard, hover, menus, workspace, and shell. Repository: pelagornis/refineui-desktop. Primary target is macOS on Apple Silicon. Linux and Windows build and run.",
        "",
        "Generated by `scripts/gen_llms.py` from the public crate code graph. Do not edit this file by hand. Read it first. Coding rules are in [AGENTS.md](AGENTS.md). The human guide is [README.md](README.md).",
        "",
        "## Use",
        "",
        "```toml",
        "[dependencies]",
        'gpui = "0.2.2"',
        'refineui = { git = "https://github.com/pelagornis/refineui-desktop" }',
        "```",
        "",
        "```rust",
        "use refineui::prelude::*;",
        "",
        "refineui::init(cx);",
        "refineui::root(cx).child(",
        '    Button::new("save", "Save").on_click(|_, _, _| {}),',
        ")",
        "```",
        "",
        "Pass `refineui::Assets` to `Application::with_assets`. Real backdrop blur needs the `material` feature and the vendored gpui patch in `vendor/gpui`. Without `material`, `refineui` works with stock gpui 0.2.2.",
        "",
        "- [Installation](docs/src/content/docs/getting-started/installation.mdx)",
        "- [Theming](docs/src/content/docs/getting-started/theming.mdx)",
        "- [Architecture](docs/src/content/docs/architecture/overview.mdx)",
        "- [Component inventory](docs/src/content/docs/architecture/inventory.mdx): every page, type, and source file",
        "- Gallery: `cargo run -p refineui-gallery`",
        "- Refresh this index: `python3 scripts/gen_llms.py`",
        "",
        "## Map",
        "",
        "- [AGENTS.md](AGENTS.md): layers, contracts, commands",
        "- [README.md](README.md): crates, quick start, component families",
        "- `crates/refineui-foundation`: GPUI-free tokens and contracts",
        "- `crates/refineui`: theme, components, interaction, workspace, shell",
        "- `crates/refineui-material`: Material Engine",
        "- `crates/refineui-tokens`: compatibility re-export of foundation",
        "- Docs source: `docs/src/content/docs/`",
        "",
        "## Components",
        "",
        "Public types re-exported from `refineui::components` and `refineui::prelude`, collected from the code graph.",
        "",
    ]

    def section(title: str, found: dict[str, list[str]]) -> None:
        lines.append(f"### {title}")
        lines.append("")
        for path, names in found.items():
            label = ", ".join(f"`{name}`" for name in names)
            lines.append(f"- {label}: [{Path(path).name}]({path})")
        lines.append("")

    section("Kit", components)
    section("Shell", shell)
    section("Workspace", workspace)
    lines += [
        "Public components re-export from `refineui::prelude`. Source lives under `crates/refineui/src/components/`, `shell/`, and `workspace/`.",
        "",
        "## Siblings",
        "",
        "- iOS: `../refineui-apple/llms.txt`",
        "- Android: `../refineui-android/llms.txt`",
        "- Web: `../refineui/llms.txt`",
        "- Web visual reference: https://ui.pelagornis.com",
        "",
    ]
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--check", action="store_true", help="exit 1 if llms.txt is stale")
    args = parser.parse_args()
    graph = build_graph()
    body = render(collect_components(graph), collect_layer(graph, "shell"), collect_layer(graph, "workspace"))
    current = OUT.read_text() if OUT.exists() else ""
    if args.check:
        if current != body:
            print("llms.txt is out of date; run python3 scripts/gen_llms.py", file=sys.stderr)
            return 1
        print("llms.txt is up to date")
        return 0
    if current != body:
        OUT.write_text(body)
        print(f"wrote {OUT.relative_to(ROOT)}")
    else:
        print("llms.txt unchanged")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
