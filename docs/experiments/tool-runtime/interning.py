"""Canonical construction and atomic quota reservations for dynamic tools."""

from __future__ import annotations

from dataclasses import dataclass, replace

from explorer import Scenario


@dataclass(frozen=True)
class InternState:
    stages: tuple[str, str] = ("new", "new")
    promise_owner: int | None = None
    pool_token: int | None = None
    published: tuple[int | None, int | None] = (None, None)
    constructors: int = 0


def intern_scenario(name: str, *, check_then_construct: bool = False) -> Scenario[InternState]:
    def successors(state: InternState):
        for index, stage in enumerate(state.stages):
            stages = list(state.stages)
            if stage == "new":
                if state.pool_token is not None:
                    stages[index] = "loaded"
                    published = list(state.published)
                    published[index] = state.pool_token
                    yield f"loader {index}: reuse canonical tool", replace(
                        state, stages=tuple(stages), published=tuple(published),
                    )
                elif check_then_construct:
                    stages[index] = "saw_missing"
                    yield f"loader {index}: observe missing entry", replace(state, stages=tuple(stages))
                elif state.promise_owner is None:
                    stages[index] = "building"
                    yield f"loader {index}: atomically install construction promise", replace(
                        state, stages=tuple(stages), promise_owner=index,
                        constructors=state.constructors + 1,
                    )
            elif stage == "saw_missing":
                stages[index] = "building"
                yield f"loader {index}: construct after stale missing check", replace(
                    state, stages=tuple(stages), constructors=state.constructors + 1,
                )
            elif stage == "building":
                stages[index] = "loaded"
                token = index + 1
                published = list(state.published)
                published[index] = token
                yield f"loader {index}: publish constructed tool {token}", replace(
                    state, stages=tuple(stages), pool_token=token, published=tuple(published),
                )

    def violation(state: InternState):
        for token in state.published:
            if token is not None and token != state.pool_token:
                return "concurrent registration replaced an instance already exposed to another scope"
        return None

    return Scenario(
        name, InternState(), successors, violation, check_then_construct,
        ("two loaders of one logical tool; constructor and pool publication can interleave",
         "installing a promise is atomic; construction runs outside the pool lock",
         "models successful construction, not schema changes or persistence failure"),
    )


@dataclass(frozen=True)
class QuotaState:
    stages: tuple[str, str] = ("new", "new")
    reserved: int = 0
    connected: int = 0


def quota_scenario(name: str, *, reserve_after_connect: bool = False) -> Scenario[QuotaState]:
    def successors(state: QuotaState):
        for index, stage in enumerate(state.stages):
            stages = list(state.stages)
            if stage == "new":
                if state.reserved + state.connected >= 1:
                    stages[index] = "rejected"
                    yield f"server {index}: capacity error", replace(state, stages=tuple(stages))
                else:
                    stages[index] = "connecting"
                    yield f"server {index}: {'check' if reserve_after_connect else 'reserve'} connection slot", replace(
                        state, stages=tuple(stages),
                        reserved=state.reserved + int(not reserve_after_connect),
                    )
            elif stage == "connecting":
                stages[index] = "connected"
                yield f"server {index}: connection completes", replace(
                    state, stages=tuple(stages), connected=state.connected + 1,
                    reserved=state.reserved - int(not reserve_after_connect),
                )
                stages[index] = "failed"
                yield f"server {index}: connection fails and releases reservation", replace(
                    state, stages=tuple(stages), reserved=state.reserved - int(not reserve_after_connect),
                )

    def violation(state: QuotaState):
        if state.reserved < 0 or state.reserved + state.connected > 1:
            return "concurrent connections exceeded the root quota"
        return None

    return Scenario(
        name, QuotaState(), successors, violation, reserve_after_connect,
        ("two different servers, one root connection slot, connect may succeed or fail",
         "reservation is atomic and precedes external allocation in the corrected model"),
    )
