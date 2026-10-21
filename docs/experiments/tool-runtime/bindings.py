"""Wire encoding is independent of execution location; events keep call identity."""

from __future__ import annotations

from dataclasses import dataclass, replace

from explorer import Scenario


@dataclass(frozen=True)
class BindingState:
    encoding: str = "unset"
    executor: str = "unset"
    supported: bool = True
    resource_required: bool = False
    resource_leased: bool = False
    route: str = "unset"


def binding_scenario(
    name: str, *, infer_from_encoding: bool = False, skip_provider_resources: bool = False,
) -> Scenario[BindingState]:
    def successors(state: BindingState):
        if state.encoding == "unset":
            for encoding in ("function", "native"):
                for executor in ("client", "provider"):
                    for supported in (False, True):
                        for resource_required in (False, True):
                            yield (
                                f"compile {encoding}/{executor}, supported={supported}, resource={resource_required}",
                                BindingState(encoding, executor, supported, resource_required),
                            )
        elif state.route == "unset":
            bypass = skip_provider_resources and state.executor == "provider"
            if state.supported and state.resource_required and not state.resource_leased and not bypass:
                yield "obtain declared resource lease", replace(state, resource_leased=True)
                return
            if not state.supported:
                route = "unavailable"
            elif infer_from_encoding:
                route = "provider" if state.encoding == "native" else "client"
            else:
                route = state.executor
            yield f"dispatch using {route}", replace(state, route=route)

    def violation(state: BindingState):
        if state.route == "unset":
            return None
        expected = state.executor if state.supported else "unavailable"
        if state.route != expected:
            return "wire encoding was mistaken for the party responsible for execution"
        if state.supported and state.resource_required and not state.resource_leased:
            return "provider execution began without its declared resource lease"
        return None

    return Scenario(
        name, BindingState(), successors, violation, infer_from_encoding or skip_provider_resources,
        ("2 encodings x 2 execution locations x supported/unsupported x resource/no resource",
         "combinations describe the abstract contract, not support promised by any provider API"),
    )


@dataclass(frozen=True)
class EpochState:
    stage: int = 0
    old_event_pending: bool = False
    event_target: int | None = None
    tool_allocation: int = 1


def event_scenario(name: str, *, route_to_current: bool = False) -> Scenario[EpochState]:
    def successors(state: EpochState):
        if state.stage == 0:
            yield "call 0 settles, but its progress event is delayed", replace(
                state, stage=1, old_event_pending=True,
            )
        elif state.stage == 1:
            yield "recover resource into generation 1, retain the tool object", replace(state, stage=2)
        elif state.stage == 2:
            yield "begin call 1 using generation 1", replace(state, stage=3)
        elif state.stage == 3:
            yield "call 1 settles", replace(state, stage=4)
        if state.old_event_pending:
            target = 1 if route_to_current and state.stage >= 3 else 0
            yield "deliver delayed event belonging to call 0 / generation 0", replace(
                state, old_event_pending=False, event_target=target,
            )

    def violation(state: EpochState):
        if state.tool_allocation != 1:
            return "resource recovery replaced the inherited tool object"
        if state.event_target not in (None, 0):
            return "a delayed old-generation event contaminated a different invocation"
        return None

    return Scenario(
        name, EpochState(), successors, violation, route_to_current,
        ("two sequential calls, one explicit resource recovery, one delayed event",
         "external state continuity and replay are not implied by stable tool identity"),
    )
