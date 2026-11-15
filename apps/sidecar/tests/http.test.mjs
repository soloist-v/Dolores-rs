import test from "node:test";
import assert from "node:assert/strict";
import { createHttpTransport } from "../src/api/transports/http.ts";
import { CONNECTION_RESTORED_EVENT, DATA_CHANGED_EVENT } from "../src/api/events.ts";
const tick = () => new Promise((resolve) => setImmediate(resolve));
class FakeWebSocket {
  static instances = [];
  closed = false;
  constructor(url) { this.url=String(url); FakeWebSocket.instances.push(this); }
  receive(data) { this.onmessage?.({data:JSON.stringify(data)}); }
  ready(seq=0) { this.receive({type:"ready",epoch:"test",seq}); }
  close() { this.closed=true; this.onclose?.(); }
}
function setup(t,fetcher=async()=>new Response("[]")) {
  FakeWebSocket.instances=[];
  t.mock.method(globalThis,"fetch",fetcher);
  const old=globalThis.WebSocket;globalThis.WebSocket=FakeWebSocket;
  const adapter=createHttpTransport("https://host.test/");
  t.after(()=>{for(const source of FakeWebSocket.instances) { source.onclose=undefined;source.close(); }globalThis.WebSocket=old;});
  return adapter;
}
test("first HTTP query waits for server subscription ready, including after socket open",async(t)=>{
  const calls=[];
  const adapter=setup(t,async(url,options)=>{calls.push({url,options});return new Response(url.endsWith("event_states")?"[]":'{"items":[]}');});
  const result=adapter.request("list_sessions",{request:{projectId:"p1",offset:10}});
  await tick();assert.equal(calls.length,0);
  const socket=FakeWebSocket.instances[0];assert.equal(socket.url,"wss://host.test/api/events");
  socket.onopen?.();await tick();assert.equal(calls.length,0);
  socket.ready();assert.deepEqual(await result,{items:[]});
  const call=calls.find(call=>call.url.endsWith("list_sessions"));
  assert.equal(call.options.credentials,"include");
  assert.deepEqual(JSON.parse(call.options.body),{request:{projectId:"p1",offset:10}});
});
test("HTTP errors and empty successful responses retain their semantics",async(t)=>{
  const adapter=setup(t,async(url)=>new Response(url.endsWith("event_states")?"[]":"missing",{status:url.endsWith("event_states")?200:404}));
  const request=adapter.request("load_session_summary");FakeWebSocket.instances[0].ready();
  await assert.rejects(request,/missing/);
  t.mock.method(globalThis,"fetch",async()=>new Response(null,{status:204}));
  assert.equal(await adapter.request("stop_session"),undefined);
});
test("topics share one broadcast connection and unsubscribe independently",async(t)=>{
  const adapter=setup(t),received=[];
  const a=await adapter.subscribe(DATA_CHANGED_EVENT,event=>received.push(["a",event.payload]));
  const b=await adapter.subscribe(DATA_CHANGED_EVENT,event=>received.push(["b",event.payload]));
  assert.equal(FakeWebSocket.instances.length,1);
  const socket=FakeWebSocket.instances[0];socket.ready();
  socket.receive({type:"changed",seq:1,topic:DATA_CHANGED_EVENT,key:"session",metadata:{entityKind:"session_list"}});
  assert.deepEqual(received.map(row=>row[0]),["a","b"]);
  a();a();socket.receive({type:"changed",seq:2,topic:DATA_CHANGED_EVENT,key:"session",metadata:{entityKind:"session"}});
  assert.deepEqual(received.map(row=>row[0]),["a","b","b"]);assert.equal(socket.closed,false);
  b();assert.equal(socket.closed,true);
});
test("reconnection and sequence gaps trigger full refresh",async(t)=>{
  const adapter=setup(t);let refreshes=0;
  const dispose=await adapter.subscribe(CONNECTION_RESTORED_EVENT,()=>refreshes++);
  const socket=FakeWebSocket.instances[0];socket.ready();assert.equal(refreshes,0);
  socket.ready();assert.equal(refreshes,1);
  socket.receive({type:"changed",seq:5,topic:DATA_CHANGED_EVENT,key:"session",metadata:{}});
  assert.equal(refreshes,2);
  socket.receive({type:"resync"});assert.equal(refreshes,3);dispose();
});
test("notifications retrieve runtime content over HTTP and coalesce changes during a query",async(t)=>{
  let resolve,requests=0;
  const adapter=setup(t,async(url)=>{
    if(url.endsWith("event_states"))return new Response("[]");
    requests++;
    if(requests===1)return new Promise(done=>{resolve=done;});
    return new Response('{"sessionId":"s1","state":"completed"}');
  });
  const seen=[];const dispose=await adapter.subscribe("sidecar://agent-run-state",event=>seen.push(event.payload));
  const socket=FakeWebSocket.instances[0];socket.ready();await tick();
  socket.receive({type:"changed",seq:1,topic:"sidecar://agent-run-state",key:"s1"});
  socket.receive({type:"changed",seq:2,topic:"sidecar://agent-run-state",key:"s1"});
  assert.equal(requests,1);assert.deepEqual(seen,[]);
  resolve(new Response('{"sessionId":"s1","state":"running"}'));
  await tick();await tick();assert.equal(requests,2);
  assert.deepEqual(seen,[{sessionId:"s1",state:"completed"}]);dispose();
});
test("connection retries gate queries until a new ready",async(t)=>{
  const adapter=setup(t);const dispose=await adapter.subscribe(DATA_CHANGED_EVENT,()=>{});
  FakeWebSocket.instances[0].ready();await tick();FakeWebSocket.instances[0].close();
  let resolved=false;const request=adapter.request("list_sessions").then(()=>{resolved=true;});
  await tick();assert.equal(resolved,false);
  // The request itself eagerly re-establishes a disconnected connection.
  FakeWebSocket.instances.at(-1).ready();await request;assert.equal(resolved,true);dispose();
});
test("initial queries survive a disconnect before the first ready",async(t)=>{
  const adapter=setup(t);
  const dispose=await adapter.subscribe(DATA_CHANGED_EVENT,()=>{});
  const first=adapter.request("list_sessions");
  FakeWebSocket.instances[0].close();
  const second=adapter.request("list_projects");
  FakeWebSocket.instances.at(-1).ready();
  await Promise.all([first,second]);dispose();
});
test("resync retries stale reads while leaving mutations single execution",async(t)=>{
  let release, reads=0, writes=0;
  const adapter=setup(t,async(url)=>{
    if(url.endsWith("event_states"))return new Response("[]");
    if(url.endsWith("send_user_input")){writes++;return new Response('{"id":"created"}');}
    reads++;
    if(reads===1)return new Promise(resolve=>{release=resolve;});
    return new Response('{"version":2}');
  });
  const dispose=await adapter.subscribe(DATA_CHANGED_EVENT,()=>{});
  const read=adapter.request("list_sessions");FakeWebSocket.instances[0].ready();await tick();
  FakeWebSocket.instances[0].receive({type:"resync"});
  release(new Response('{"version":1}'));
  assert.deepEqual(await read,{version:2});assert.equal(reads,2);
  await adapter.request("send_user_input");assert.equal(writes,1);dispose();
});
test("late recovery state cannot overwrite a newer run transition",async(t)=>{
  let release, recoveryReads=0;
  const adapter=setup(t,async(url,options)=>{
    if(url.endsWith("event_states"))return new Response("[]");
    const args=JSON.parse(options.body);
    if(args.topic==="sidecar://agent-run-state")return new Response('{"sessionId":"s1","runId":"r1","state":"completed"}');
    if(++recoveryReads===1)return new Promise(resolve=>{release=resolve;});
    return new Response("null");
  });
  const recovery=[];
  const disposeRecovery=await adapter.subscribe("sidecar://context-recovery",event=>recovery.push(event.payload));
  const disposeState=await adapter.subscribe("sidecar://agent-run-state",()=>{});
  const socket=FakeWebSocket.instances[0];socket.ready();await tick();
  socket.receive({type:"changed",seq:1,topic:"sidecar://context-recovery",key:"s1"});
  socket.receive({type:"changed",seq:2,topic:"sidecar://agent-run-state",key:"s1"});
  release(new Response('{"sessionId":"s1","state":"progress","message":"old progress"}'));
  await tick();await tick();assert.equal(recoveryReads,2);assert.deepEqual(recovery,[]);
  disposeRecovery();disposeState();
});

test("frozen conversation resources resolve against the connected server", () => {
  const adapter = createHttpTransport("https://phone-host.test:4100/");
  assert.equal(adapter.resourceUrl("/api/sessions/s/resources/hash"), "https://phone-host.test:4100/api/sessions/s/resources/hash");
});
