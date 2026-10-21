"""Instrumented Tool allocations and logical view-entry copies, not a design score.

The workload forks children from an unchanged root, then hides one tool in a
subset of children. This measures the view operation only, not agent creation,
DB/catalog persistence, provider serialization, network I/O, hidden interpreter
copies, or allocator bytes. Counters count objects constructed and entries in
the explicitly constructed views, not CPython's physical memory traffic.
"""

from __future__ import annotations

from dataclasses import asdict, dataclass, field


@dataclass(eq=False, frozen=True)
class Tool:
    key: int


@dataclass
class Counts:
    tool_allocations: int = 0
    fork_reference_copies: int = 0
    mutation_reference_copies: int = 0

    def tool(self, key: int) -> Tool:
        self.tool_allocations += 1
        return Tool(key)


@dataclass
class Scope:
    view: list[Tool | None] | tuple[Tool | None, ...]
    mode: str
    counts: Counts = field(repr=False)

    def inherit(self) -> Scope:
        if self.mode == "factory":
            return Scope(
                [None if tool is None else self.counts.tool(tool.key) for tool in self.view],
                self.mode, self.counts,
            )
        if self.mode == "eager":
            self.counts.fork_reference_copies += len(self.view)
            return Scope(list(self.view), self.mode, self.counts)
        assert isinstance(self.view, tuple)
        return Scope(self.view, self.mode, self.counts)

    def hide(self, index: int) -> None:
        if self.mode == "snapshot":
            self.counts.mutation_reference_copies += len(self.view)
            self.view = tuple(None if position == index else tool for position, tool in enumerate(self.view))
        else:
            self.view[index] = None


def workload(tools: int, children: int, mutations: int) -> dict:
    if tools < 1 or children < 1 or not 0 <= mutations <= children:
        raise ValueError("tools/children must be positive; mutate at most once per child")
    results = {}
    for mode in ("factory", "eager", "snapshot"):
        counts = Counts()
        objects = tuple(counts.tool(key) for key in range(tools))
        root = Scope(objects if mode == "snapshot" else list(objects), mode, counts)
        descendants = [root.inherit() for _ in range(children)]
        same_tools = all(
            all(parent is inherited for parent, inherited in zip(root.view, child.view))
            for child in descendants
        )
        same_snapshot = all(root.view is child.view for child in descendants)
        for child in descendants[:mutations]:
            child.hide(tools - 1)
        assert root.view[-1] is not None
        assert all(child.view[-1] is None for child in descendants[:mutations])
        assert all(child.view[-1] is not None for child in descendants[mutations:])
        results[mode] = {
            **asdict(counts),
            "same_tool_objects": same_tools,
            "shared_initial_snapshot": same_snapshot,
        }
    return {"tools": tools, "children": children, "mutated_children": mutations, "models": results}


def workloads() -> list[dict]:
    return [
        workload(tools, children, min(4, children))
        for tools in (1, 16, 128, 1024)
        for children in (1, 4, 32)
    ]
