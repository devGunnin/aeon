const {open}=require('./frames.cjs'); const fs=require('fs');
const off='(()=>{const s=new CSSStyleSheet();s.replaceSync(".card-column{animation:none!important}");document.adoptedStyleSheets=[s]})()';
const probe='JSON.stringify({col:getComputedStyle(document.querySelector(".card-column")).opacity,an:getComputedStyle(document.querySelector(".card-column")).animationName})';
(async()=>{ for (const [name,fix,media] of [['plain',0,[]],['noanim',1,[]],['reduced',0,[{name:'prefers-reduced-motion',value:'reduce'}]]]) {
 const p=await open('http://127.0.0.1:'+(process.env.PORT||7733)+'/#/inbox/5',{media}); if(fix) await p.ev(off); await p.idle(20);
 const d=__dirname+'/../fr/h5'+name; fs.rmSync(d,{recursive:true,force:true}); fs.mkdirSync(d,{recursive:true}); const ps=[];
 for(let i=0;i<28;i++){ if(i%2===0) await p.key(i%4===0?'k':'j'); fs.writeFileSync(`${d}/${String(i).padStart(3,'0')}.png`,await p.frame()); if(i<4) ps.push(await p.ev(probe)); }
 console.log(name,ps.join(' ')); p.close(); }
 setTimeout(()=>process.exit(),600);})();
