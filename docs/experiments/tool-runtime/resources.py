"""One resource, two independent callers, and all finite interleavings.

Startup belongs to the owner. Cancellation requests are distinct from worker
settlement. A deadline can report failure/quarantine, never fictitious cleanup.
"""

from __future__ import annotations

from dataclasses import dataclass, replace

from explorer import Scenario


@dataclass(frozen=True)
class Call:
    phase: str = "new"
    checked: bool = False
    start_requested: bool = False
    cancelled: bool = False
    lease: bool = False


@dataclass(frozen=True)
class State:
    owner: str = "open"
    resource: str = "dormant"
    startup_pending: bool = False
    cleanup_pending: bool = False
    starts: int = 0
    closes: int = 0
    calls: tuple[Call, Call] = (Call(), Call())
    bad_admission: bool = False
    cancellation_damage: bool = False


def updated_call(state: State, index: int, call: Call, **fields) -> State:
    calls = list(state.calls)
    calls[index] = call
    return replace(state, calls=tuple(calls), **fields)


def resource_scenario(
    name: str, *, bug: str | None = None, cleanup_only_on_shutdown: bool = False,
) -> Scenario[State]:
    def successors(state: State):
        for index, call in enumerate(state.calls):
            if call.phase == "new" and state.owner == "open":
                if bug == "split_admission" and not call.checked:
                    yield f"call {index}: check owner is open", updated_call(
                        state, index, replace(call, checked=True),
                    )
                elif bug != "split_admission" or call.checked:
                    yield f"call {index}: admit and acquire ticket", updated_call(
                        state, index, replace(call, phase="waiting", lease=True),
                    )
            elif (
                bug == "split_admission" and call.phase == "new" and call.checked
                and state.owner != "open"
            ):
                yield f"call {index}: reserve after stale open check", updated_call(
                    state, index, replace(call, phase="waiting", lease=True),
                    bad_admission=True,
                )

            if call.phase not in {"waiting", "running"}:
                continue
            if not call.cancelled:
                changes = {}
                other_waits = any(
                    j != index and c.phase in {"waiting", "running"} and not c.cancelled
                    for j, c in enumerate(state.calls)
                )
                if bug == "shared_cancel" and state.startup_pending:
                    changes = dict(
                        resource="failed", startup_pending=False,
                        cancellation_damage=other_waits,
                    )
                if bug == "child_closes" and index == 1 and state.starts:
                    changes = dict(resource="closed", closes=state.closes + 1)
                release = bug == "early_cancel_release" and call.phase == "running"
                cancelled = replace(call, cancelled=True, lease=call.lease and not release)
                if call.phase == "waiting":
                    cancelled = replace(cancelled, phase="done", lease=False)
                yield f"call {index}: request cancellation", updated_call(
                    state, index, cancelled, **changes,
                )

            if call.phase == "waiting":
                if call.cancelled or state.owner != "open" or state.resource == "failed":
                    yield f"call {index}: settle waiter", updated_call(
                        state, index, replace(call, phase="done", lease=False),
                    )
                elif state.resource == "dormant":
                    yield f"call {index}: start owner-managed resource", updated_call(
                        state, index, replace(call, start_requested=True),
                        resource="starting", startup_pending=True,
                        starts=state.starts + 1,
                    )
                elif state.resource == "ready":
                    yield f"call {index}: begin I/O", updated_call(
                        state, index, replace(call, phase="running"),
                    )
                elif (
                    state.resource == "starting" and bug == "per_waiter_start"
                    and not call.start_requested
                ):
                    yield f"call {index}: independently start the shared resource", updated_call(
                        state, index, replace(call, start_requested=True), starts=state.starts + 1,
                    )
            else:
                yield f"call {index}: worker settles", updated_call(
                    state, index, replace(call, phase="done", lease=False),
                )

        if state.startup_pending:
            if state.owner == "open" or not cleanup_only_on_shutdown:
                yield "startup completes successfully", replace(
                    state, resource="ready", startup_pending=False,
                )
            else:
                yield "startup completes into cleanup-only state", replace(
                    state, resource="cleanup", startup_pending=False,
                )
            yield "startup fails after partial allocation", replace(
                state, resource="failed", startup_pending=False,
            )

        if state.owner == "open":
            yield "owner begins shutdown (closes admission)", replace(state, owner="draining")
        if state.cleanup_pending:
            yield "cleanup hook settles; publish successful shutdown", replace(
                state, owner="closed", resource="closed", cleanup_pending=False,
            )
        if state.owner == "draining":
            busy = state.startup_pending or any(c.lease for c in state.calls)
            if not busy and not state.cleanup_pending:
                if state.starts:
                    yield "begin asynchronous cleanup hook", replace(
                        state, resource="closing", cleanup_pending=True,
                        closes=state.closes + 1,
                        owner="closed" if bug == "early_close_reply" else "draining",
                    )
                else:
                    yield "publish shutdown without a resource to close", replace(
                        state, owner="closed", resource="closed",
                    )
            if bug == "forget_startup" and not any(c.lease for c in state.calls):
                yield "close without awaiting startup", replace(
                    state, owner="closed", resource="closed",
                    closes=state.closes + int(state.starts > 0),
                )
            if busy or state.cleanup_pending:
                yield "deadline: quarantine, report incomplete shutdown", replace(
                    state, owner="quarantined",
                )
        if state.owner == "quarantined":
            if not state.startup_pending and not any(c.lease for c in state.calls) and not state.cleanup_pending:
                if state.starts:
                    yield "supervisor begins late cleanup", replace(
                        state, resource="closing", cleanup_pending=True, closes=state.closes + 1,
                    )
                else:
                    yield "supervisor retires unstarted resource", replace(
                        state, owner="closed", resource="closed",
                    )

    def violation(state: State):
        if state.bad_admission:
            return "a call was admitted after the owner closed admission"
        if state.cancellation_damage:
            return "one caller cancelled another caller's shared startup"
        if state.starts > 1 or state.closes > 1:
            return "a resource generation was started or closed more than once"
        if state.cleanup_pending and (state.startup_pending or any(c.lease for c in state.calls)):
            return "resource cleanup began while startup or call ownership was still live"
        if state.resource == "closed" and state.owner == "open":
            return "a child closed its owner's resource"
        if state.owner == "closed" and (
            state.resource != "closed" or state.startup_pending or state.cleanup_pending
            or any(c.lease for c in state.calls)
        ):
            return "successful shutdown was published with live work or a resurrected resource"
        for call in state.calls:
            if call.phase in {"waiting", "running"} and not call.lease:
                return "cancellation released ownership before the worker settled"
            if call.phase == "running" and state.resource == "closed":
                return "a worker can use a resource after it was closed"
        return None

    return Scenario(
        name, State(), successors, violation, bug is not None,
        ("one resource generation, two calls, one owner shutdown",
         "worker/startup settlement is an environment action, not assumed to occur by a deadline",
         "admission and lease acquisition are one atomic transition unless mutated"),
    )
