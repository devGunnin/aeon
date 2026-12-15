const {launch}=require('./pw.cjs'); const fs=require('fs'); const S=__dirname+'/..';
const sizes=[[390,844],[768,1024],[1440,960],[2560,1440]];
const first=(l)=>{for(const f of fs.readdirSync(`${S}/first-${l}`).sort()){const t=fs.readFileSync(`${S}/first-${l}/${f}`,'utf8');const c=JSON.parse(t).cards.find(c=>c.id===8);if(c&&!c.lands)return [t,c];}throw new Error('no first moment')};
(async()=>{const b=await launch(); let bad=0;
for(const [l,p] of [['before',7733],['after',7743]]) for(const [w,h] of sizes) for(const colorScheme of ['light','dark']) for(const view of ['pictures','unread','revised']){
 const ctx=await b.newContext({viewport:{width:w,height:h},colorScheme,reducedMotion:'reduce',hasTouch:w<800}); const g=await ctx.newPage();
 const id={pictures:6,unread:8,revised:4}[view]; const [list,early]=first(l);
 await g.clock.setFixedTime((early.created_at+ (view==='unread'?2:60))*1000);
 if(view==='unread'){ await g.route(/\/api\/cards(\?.*)?$/,r=>r.fulfill({contentType:'application/json',body:list})); await g.route(/\/api\/cards\/8(\?.*)?$/,r=>r.fulfill({json:{card:early,messages:[]}})); }
 await g.goto(`http://127.0.0.1:${p}/#/inbox/${id}`); await g.waitForSelector('.card .options'); await g.waitForTimeout(400);
 if(view==='pictures'&&w<1000) await g.evaluate(()=>document.querySelector('.card-change').scrollIntoView({block:'center'}));
 if(view==='revised'){ const rev=()=>g.evaluate(async i=>{const c=(await (await fetch('/api/cards/'+i)).json()).card;return [c.revision,c.work]},id); const [r]=await rev();
  await g.evaluate(()=>document.querySelector('.card-answers').scrollIntoView({block:'center'})); await g.click('.option >> nth=1');
  const st=await g.evaluate(async i=>(await fetch(`/api/cards/${i}/recheck`,{method:'POST'})).status,id); if(st!==200) throw new Error('recheck '+st);
  for(let i=0;i<80;i++){const [n,work]=await rev(); if(n>r&&!work) break; await g.waitForTimeout(250); if(i===79) throw new Error('not revised');}
  await g.waitForTimeout(400); await g.evaluate(()=>document.querySelector('.card-answers').scrollIntoView({block:'center'})); }
 await g.waitForTimeout(200); const over=await g.evaluate(()=>document.documentElement.scrollWidth>innerWidth||[...document.querySelectorAll('.inbox-pane')].some(e=>e.scrollWidth>e.clientWidth)); if(over){bad++;console.log('OVERFLOW',l,view,w)}
 fs.mkdirSync(`${S}/out/review/${l}`,{recursive:true}); await g.screenshot({path:`${S}/out/review/${l}/${view}-${w}-${colorScheme}.png`}); await ctx.close(); }
 await b.close(); console.log('done, overflow',bad);})().catch(e=>{console.error(e);process.exit(1)});
