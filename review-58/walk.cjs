const {open}=require('./frames.cjs'); const fs=require('fs');
(async()=>{ for (const [label,port] of [['new',7741],['old',7742]]) for (const [theme,every] of [['light',2],['dark',1]]) {
 const p=await open(`http://127.0.0.1:${port}/#/inbox/1`,{media:[{name:'prefers-color-scheme',value:theme}]}); await p.idle(20);
 const d=`${__dirname}/fr/walk-${label}-${theme}-${every}`; fs.rmSync(d,{recursive:true,force:true}); fs.mkdirSync(d,{recursive:true});
 const keys='jjjjkkkkjjjjkk'.split(''); const at=[]; let n=0;
 for(let i=0;i<28;i++){ if(i%every===0){ await p.key(keys[n++%keys.length]); } fs.writeFileSync(`${d}/${String(i).padStart(3,'0')}.png`,await p.frame()); at.push(await p.ev('location.hash.split("/").pop()')); }
 console.log(label,theme,every,at.join(' ')); p.close(); }
 setTimeout(()=>process.exit(),600);})();
