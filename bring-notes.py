"""Brings the notes from Sticky Notes into Bilet, and unsaved Notepad text into Documents\\Notițe.
Run it before remove-windows-apps.ps1. It deletes and changes nothing of what was there."""
import os,sqlite3,glob,re,json,shutil,tempfile
L=os.environ['LOCALAPPDATA']+'/Packages/';A=os.environ['APPDATA']+'/Bilet/'
T=tempfile.mkdtemp()+'/'
s=L+'Microsoft.MicrosoftStickyNotes_8wekyb3d8bbwe/LocalState/plum.sqlite'
for e in ('','-wal','-shm'):
    if os.path.exists(s+e): shutil.copy2(s+e,T+'plum.sqlite'+e)
C={'Yellow':0,'Green':1,'Blue':2,'Pink':3,'Purple':4,'White':5,'Charcoal':5,'Gray':5}
rows=[]
if os.path.exists(T+'plum.sqlite'):
    db=sqlite3.connect(T+'plum.sqlite')
    rows=db.execute('select Text,Theme,IsOpen from Note where DeletedAt is null order by CreatedAt').fetchall()
    db.close()
shutil.rmtree(T,ignore_errors=True)
f=A+'biletele.json';old=json.load(open(f,encoding='utf8'))['biletele'] if os.path.exists(f) else []
have={b['text'].strip() for b in old};n=max([b['id'] for b in old],default=0);added=0
for i,(t,c,o) in enumerate(rows):
    t=re.sub(r'\\id=[0-9a-f-]{36} ?','',t or '').replace('\r\n','\n').replace('\r','\n').strip()
    if not t or t in have: continue
    n+=1;added+=1;old.append(dict(id=n,text=t,culoare=C.get(c,0),deasupra=False,strans=not o,loc=[140.+300*(i%4),120.+300*(i//4),280.,280.]))
os.makedirs(A,exist_ok=True);json.dump({'biletele':old},open(f,'w',encoding='utf8'),ensure_ascii=False,indent=2)
print('notes brought:',added,'of',len(rows))
def uleb(b,i):
    v=k=0
    while True:
        x=b[i];i+=1;v|=(x&127)<<k;k+=7
        if x<128:return v,i
d=os.path.expanduser('~/Documents/Notițe/');os.makedirs(d,exist_ok=True);k=0
for p in glob.glob(L+'Microsoft.WindowsNotepad_8wekyb3d8bbwe/LocalState/TabState/*.bin'):
    b=open(p,'rb').read()
    if len(b)<12 or b[:2]!=b'NP' or b[3]!=0 or p.endswith(('.0.bin','.1.bin')): continue
    for i in range(4,40):
        m,j=uleb(b,i)
        if m>0 and len(b)-(j+2*m)==5:
            t=b[j:j+2*m].decode('utf-16le').replace('\r\n','\n').replace('\r','\n');k+=1
            o=d+f'Text nesalvat din Notepad{"" if k==1 else f" ({k})"}.txt'
            if not os.path.exists(o): open(o,'w',encoding='utf8',newline='\r\n').write(t)
            print('unsaved text:',len(t),'characters');break
