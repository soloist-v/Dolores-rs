"""Finite protocol/ownership model. Standard library only; not a Rust proof."""
from collections import Counter, deque
from dataclasses import dataclass, replace
from itertools import product
from pathlib import Path
import json

BUDGET = 2

@dataclass(frozen=True)
class State:
    script: tuple
    step: int = 0
    phase: str = 'stream'
    started: int = 0
    settled: int = 0
    committed: bool = False
    stopped: bool = False
    pending_input: bool = False
    unknown: bool = False
    history: tuple = (('request', 0),)

    @property
    def count(self):
        return 0 if self.script[self.step] == 3 else self.script[self.step]

    @property
    def mask(self):
        return (1 << self.count) - 1


def successors(s, mutant):
    def move(label, **fields):
        return label, replace(s, **fields)
    if s.phase == 'finished':
        return
    if not s.stopped:
        yield move('stop', stopped=True, history=s.history+(('stop', s.step),))
    if not s.pending_input and not s.stopped:
        yield move('accept input', pending_input=True, history=s.history+(('input', s.step),))
    if s.phase == 'stream':
        yield move('response complete', phase='response')
    if s.phase == 'response':
        count = s.count
        events = (('reasoning', s.step),) + tuple(('call', s.step*2+i) for i in range(count))
        yield move('commit ordered model turn', phase='tools', history=s.history+events)
    can_dispatch = s.phase == 'tools' or (mutant == 'early_dispatch' and s.phase == 'stream')
    if can_dispatch:
        for i in range(s.count):
            bit = 1 << i
            if not (s.started | s.settled) & bit and (not s.stopped or mutant == 'ignore_stop') and (not s.pending_input or mutant == 'ignore_input'):
                yield move(f'admit {i}', started=s.started | bit, history=s.history+(('effect', s.step*2+i),))
    if s.phase == 'tools':
        for i in range(s.count):
            bit = 1 << i
            if s.started & bit and not s.settled & bit:
                yield move(f'settle {i}', settled=s.settled | bit)
                yield move(f'unknown {i}', settled=s.settled | bit, unknown=True, stopped=True, history=s.history+(('unknown', s.step*2+i),))
            elif not (s.started | s.settled) & bit and (s.stopped or s.pending_input):
                yield move(f'not dispatched {i}', settled=s.settled | bit)
        if s.settled == s.mask and not s.committed:
            results = tuple(('result', s.step*2+i) for i in range(s.count))
            yield move('commit all correlated results', committed=True, history=s.history+results)
        ready = s.committed or mutant == 'skip_settlement'
        if ready:
            if s.stopped or (s.script[s.step] == 0 and not s.pending_input) or s.step+1 == BUDGET:
                history=s.history+((('not applied', s.step),) if s.pending_input else ())
                yield move('finish', phase='finished', pending_input=False, history=history)
            if not s.stopped and (s.script[s.step] != 0 or s.pending_input) and s.step+1 < BUDGET:
                history=s.history
                if s.pending_input:
                    history += (('apply input', s.step),)
                if mutant == 'drop_reasoning':
                    history=tuple(event for event in history if event[0]!='reasoning')
                history += (('request', s.step+1),)
                yield move('next model request', step=s.step+1, phase='stream', started=0,settled=0,committed=False,pending_input=False,history=history)


def invariant(s):
    calls,results,effects = Counter(),Counter(),Counter()
    stopped=False
    input_pending=False
    reasons=set()
    for kind,identity in s.history:
        if kind=='reasoning': reasons.add(identity)
        elif kind=='call': calls[identity]+=1
        elif kind=='result':
            results[identity]+=1
            if results[identity]!=1 or calls[identity]!=1: return 'exact correlation'
        elif kind in ('stop','unknown'): stopped=True
        elif kind=='input': input_pending=True
        elif kind in ('apply input','not applied'): input_pending=False
        elif kind=='effect':
            effects[identity]+=1
            if stopped: return 'closed admission'
            if input_pending: return 'input watermark'
            if effects[identity]!=1 or calls[identity]!=1: return 'complete turn before execution'
        elif kind=='request' and identity:
            if stopped or calls!=results: return 'settlement before continuation'
            if reasons!=set(range(identity)): return 'lossless reasoning history'
    if s.phase=='finished' and (calls!=results or s.started & ~s.settled or s.pending_input):
        return 'finished requires actual settlement'
    if s.step>=BUDGET: return 'shared run budget'
    return None


def explore(mutant=None):
    initial=[State(script) for script in product((0,1,2,3),repeat=BUDGET)]
    # 0 = final answer, 1/2 = client calls, 3 = hosted continuation (no client calls).
    queue=deque(initial)
    paths={s:[] for s in initial}
    transitions=0
    while queue:
        state=queue.popleft()
        failure=invariant(state)
        if failure:
            return {'states':len(paths),'transitions':transitions,'counterexample':{'property':failure,'trace':paths[state]}}
        for action,nxt in successors(state,mutant):
            transitions+=1
            if nxt not in paths:
                paths[nxt]=paths[state]+[action]
                queue.append(nxt)
    return {'states':len(paths),'transitions':transitions,'counterexample':None}

if __name__=='__main__':
    result={'bounds':{'rounds':BUDGET,'calls_per_round':2},'positive':explore()}
    assert result['positive']['counterexample'] is None,result
    result['negative_controls']={name:explore(name) for name in ('early_dispatch','ignore_stop','ignore_input','skip_settlement','drop_reasoning')}
    assert all(value['counterexample'] for value in result['negative_controls'].values()),result
    Path(__file__).with_name('results.json').write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n')
    print(json.dumps(result,ensure_ascii=False,indent=2))
