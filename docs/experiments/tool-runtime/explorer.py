"""Finite-state exploration, with shortest counterexample reconstruction.

Only Python's standard library is needed. Exhaustion proves absence of a violated
predicate in this finite abstraction, not correctness of a Rust implementation.
"""

from __future__ import annotations

from collections import deque
from dataclasses import dataclass
from typing import Callable, Generic, Hashable, Iterable, TypeVar


S = TypeVar("S", bound=Hashable)


@dataclass(frozen=True)
class Scenario(Generic[S]):
    name: str
    initial: S
    successors: Callable[[S], Iterable[tuple[str, S]]]
    violation: Callable[[S], str | None]
    expected_failure: bool = False
    assumptions: tuple[str, ...] = ()


@dataclass(frozen=True)
class Result:
    name: str
    states: int
    transitions: int
    max_depth: int
    exhausted: bool
    expected_failure: bool
    violation: str | None
    trace: tuple[str, ...]
    assumptions: tuple[str, ...]

    @property
    def passed(self) -> bool:
        if self.expected_failure:
            return self.violation is not None
        return self.exhausted and self.violation is None


def explore(scenario: Scenario[S], max_states: int = 300_000) -> Result:
    """BFS until fixed point or the first violation, never silently depth-cut."""
    initial = scenario.initial
    parents: dict[S, tuple[S, str] | None] = {initial: None}
    pending = deque([(initial, 0)])
    transitions = 0
    max_depth = 0

    def result(state: S, violation: str | None, exhausted: bool) -> Result:
        trace = []
        while (parent := parents[state]) is not None:
            state, label = parent
            trace.append(label)
        trace.reverse()
        return Result(
            scenario.name, len(parents), transitions, max_depth, exhausted,
            scenario.expected_failure, violation, tuple(trace), scenario.assumptions,
        )

    while pending:
        state, depth = pending.popleft()
        max_depth = max(max_depth, depth)
        if error := scenario.violation(state):
            return result(state, error, False)
        for label, successor in scenario.successors(state):
            transitions += 1
            if successor in parents:
                continue
            if len(parents) >= max_states:
                raise RuntimeError(
                    f"{scenario.name}: state bound {max_states} exceeded; "
                    "result is inconclusive, reduce the explicit abstraction or raise the bound"
                )
            parents[successor] = (state, label)
            pending.append((successor, depth + 1))
    return result(initial, None, True)
