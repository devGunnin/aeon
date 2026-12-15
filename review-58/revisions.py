import sqlite3,glob,json,collections
shown=['kind','question','title','options','withheld','unpictured','suggest','canvas','facets','backed','has_diff','change','lands','commit_sha','pr_url','blocks','problem','stale']
viol=collections.Counter(); ex={}; cards=ev=0; revs=0
for db in sorted(glob.glob('target/tmp/*/home/aeon.db')):
    c=sqlite3.connect(db); last={}
    try: rows=c.execute("select id,data from events where kind='card' order by id").fetchall()
    except Exception as e:
        cols=[r[1] for r in c.execute('pragma table_info(events)')]; print(db,e,cols); break
    for i,p in rows:
        d=json.loads(p); d=d.get('card',d)
        if d['state']!='open': continue
        ev+=1; k=(d['id'],d['revision'])
        if d['id'] not in {x[0] for x in last}: cards+=1
        if k in last:
            for f in shown:
                if last[k].get(f)!=d.get(f):
                    viol[f]+=1; ex.setdefault(f,(db.split('/')[2],d['id'],d['revision'],json.dumps(last[k].get(f))[:150],json.dumps(d.get(f))[:150]))
        else: revs+=1
        last[k]=d
print('cards',cards,'open states',ev,'revisions',revs); print(dict(viol))
for f,e in ex.items(): print(f,e)
