import assert from 'node:assert/strict';

// Shared across Chromium extension, Firefox extension and Firefox BiDi.
export async function exerciseObservations(call) {
  const overview=await call('snapshot',{});
  assert.equal(typeof overview.content,'string');assert.ok(overview.content.includes('安装指南'));assert.ok(overview.content.includes('rows=3'));
  assert.ok(overview.nextCursor);assert.ok(!overview.content.includes('hidden-secret-text'));assert.ok(!overview.content.includes('aria-secret-text'));
  assert.ok(!overview.content.includes('never-echo-this'));
  const found=await call('query',{query:{by:'text',text:'needle-after-overview'}});
  assert.equal(found.total,1);assert.equal(found.matches[0].role,'paragraph');
  const button=await call('query',{query:{by:'role',role:'button',name:'提交',exact:true}});
  assert.equal(button.total,1);assert.equal(button.matches[0].expanded,false);
  await call('snapshot',{scope:'#intro'});
  const baseline=await call('snapshot',{scope:'form'});
  await call('click',{locator:button.matches[0].reference});
  const changes=await call('snapshot',{scope:'form',since:baseline.revision});
  assert.equal(changes.mode,'delta');assert.ok(changes.changes.changed.some(n=>n.expanded===true));
  assert.equal((await call('read',{locator:'#status'})).value,'已提交');
  await call('click',{locator:'text="提交"'});
  assert.equal((await call('wait',{locator:'text=已提交',state:'visible',timeoutMs:15000})).matched,true);
  assert.equal((await call('wait',{locator:'text=Loading...',state:'hidden',timeoutMs:15000})).matched,true);
  assert.equal((await call('read',{locator:'text="已提交"'})).value,'已提交');
  const scoped=await call('query',{scope:'nav',query:{by:'role',role:'link'}});assert.equal(scoped.total,1);
  const css=await call('query',{query:{by:'css',selector:'#shadow >>> button'}});assert.equal(css.total,1);
  const heading=await call('query',{query:{by:'text',text:'系统.求',mode:'regex'}});assert.equal(heading.total,1);
  const text=(await call('read',{locator:'#intro',format:'markdown'})).value;assert.ok(text.includes('Linux'));assert.ok(text.includes('Windows'));
  assert.equal((await call('read',{locator:'#emoji-boundary',maxChars:10000})).value,'a'+'🙂'.repeat(1100));
  let first=await call('read',{locator:'#long',maxChars:1024});const oldCursor=first.nextCursor;let all=first.value;
  while(first.nextCursor) {first=await call('read',{locator:'#long',maxChars:1024,cursor:first.nextCursor});all+=first.value;}
  assert.equal(all,'中文🙂'.repeat(1500));
  const table=await call('read',{locator:'#requirements',format:'table',limit:1});assert.equal(table.total,3);assert.equal(table.rows[0].cells[0].header,true);
  const next=await call('read',{locator:'#requirements',format:'table',limit:1,cursor:table.nextCursor});assert.equal(next.rows[0].cells[0].text,'Python');
  const links=await call('read',{locator:'main',format:'links'});assert.ok(links.items.some(n=>n.href.endsWith('/guide')));
  const article=await call('read',{format:'article',maxChars:30000});assert.ok(article.value.includes('系统要求'));assert.ok(!article.value.includes('无关导航'));
  const form=await call('read',{locator:'form',format:'form'});assert.ok(form.items.some(n=>n.required));assert.ok(!JSON.stringify(form).includes('never-echo-this'));
  return oldCursor;
}
