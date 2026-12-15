const {launch}=require('./pw.cjs');
(async()=>{const b=await launch(); for(const [l,p] of [['before',7733],['after',7743]]) for(let run=0;run<3;run++){
 const g=await b.newPage({viewport:{width:1440,height:960}}); await g.goto(`http://127.0.0.1:${p}/#/inbox/7`); await g.waitForSelector('.canvas-page iframe[data-loaded]'); await g.waitForTimeout(1500);
 const gaps=await g.evaluate(()=>new Promise(done=>{const t=[];let last=performance.now();const end=last+4000;const f=n=>{t.push(n-last);last=n;n<end?requestAnimationFrame(f):done(t.slice(1))};requestAnimationFrame(f)}));
 gaps.sort((a,b)=>a-b); const src=await g.getAttribute('.canvas-page iframe','src');
 const fr=g.frames().find(f=>f!==g.mainFrame());
 const run_=fr?await fr.evaluate(()=>[document.getAnimations().filter(a=>a.playState==='running').length,getComputedStyle(document.querySelector('p')).opacity,document.compatMode]).catch(e=>String(e.message).slice(0,80)):null;
 console.log(l,run,'median',gaps[gaps.length>>1].toFixed(1),'max',gaps.at(-1).toFixed(1),'frames',gaps.length,src.slice(-12),JSON.stringify(run_));
 if(run===0) await g.screenshot({path:`${__dirname}/../spinner-${l}.png`}); await g.close(); } await b.close();})();
