#!/usr/bin/env python3
"""Live, interactive browser preview of Glance pages: the real UI over the page art.

    python scripts/art_preview.py [--port 8790] [--stage DIR] [--log-dir DIR] [--data-dir DIR]

Open http://127.0.0.1:8790/. One full-size frame, like the phone: swipe, drag or use the arrow
keys to change page, pick Day, Dawn, Dusk or Night (keys 1-4), and switch between the real UI,
the art alone, or the art with the layout boxes.

The real UI comes from `glance-preview --snapshot` (the Slint pages with sample data). Slint
embeds the art at compile time, so when anything under android/ui or android/src changes the
server rebuilds glance-preview and renders every page again; the page swaps frames in as they
arrive. Staged art (DIR/bg-<page>-<phase>.png) is shown in "Art" mode only, since it is not in
the build yet. --log-dir tails every *.log there (agent output, builds). Binds to 127.0.0.1.
"""

import argparse
import json
import os
import re
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote, urlparse

ROOT = Path(__file__).resolve().parent.parent
UI = ROOT / "android" / "ui"
SRC = ROOT / "android" / "src"
EXE = ROOT / "target" / "debug" / "glance-preview.exe"
PAGES = ["home", "world", "focus", "claude", "sessions", "ship", "music", "system", "shortcuts",
         "calendar", "settings"]
ART = {"world": "world", "calendar": "home", "settings": "home"}  # pages that borrow art
PHASES = ["day", "dawn", "dusk", "night"]
# The preview clock runs in UTC; these instants fall in each phase.
AT = {"dawn": "06:15", "day": "12:00", "dusk": "17:30", "night": "22:00"}
NAME = re.compile(r"^bg-([a-z]+)(?:-(day|dawn|dusk|night))?\.png$")

HTML = r"""<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Glance preview</title>
<style>
:root{color-scheme:dark;--line:#ffffff1f;--dim:#ffffff8c}
*{box-sizing:border-box}html,body{margin:0;height:100%}
body{background:#05070c;color:#fff;font:14px/1.4 Inter,system-ui,sans-serif;display:flex;flex-direction:column}
.bar{display:flex;flex-wrap:wrap;gap:10px;align-items:center;justify-content:center;padding:12px 16px}
.seg{display:inline-flex;padding:3px;border-radius:999px;background:#ffffff14;border:1px solid var(--line)}
.seg button{all:unset;cursor:pointer;padding:6px 14px;border-radius:999px;color:#ffffffb3;font-weight:500;
 transition:background .2s,color .2s,transform .12s}
.seg button:active{transform:scale(.96)}
.seg button[aria-pressed=true]{background:#fff;color:#0b0f19}
.stage{flex:1;display:grid;place-items:center;padding:0 16px;min-height:0}
.phone{position:relative;width:min(100%,calc((100vh - 170px)*20/9));aspect-ratio:20/9;border-radius:28px;
 overflow:hidden;background:#111;box-shadow:0 30px 80px #000a,0 0 0 10px #15171d,0 0 0 11px #2a2d35;
 touch-action:pan-y;user-select:none;cursor:grab}
.phone.drag{cursor:grabbing}
.track{position:absolute;inset:0;display:flex;transition:transform .42s cubic-bezier(.2,.8,.2,1)}
.track.drag{transition:none}
.slide{position:relative;flex:0 0 100%;height:100%}
.slide img{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;pointer-events:none}
.slide .empty{position:absolute;inset:0;display:grid;place-items:center;color:var(--dim)}
.ov{position:absolute;inset:0;pointer-events:none}
.hero{position:absolute;left:7.2%;top:7.6%;width:36%;height:34%;background:#0006;border-radius:8px}
.card{position:absolute;top:64%;height:28%;width:30%;background:#ffffff59;border-radius:12px;border:1px solid #fff4}
.badge{position:absolute;right:14px;top:12px;font-size:11px;padding:3px 9px;border-radius:999px;background:#e0a030;color:#111}
.dots{display:flex;gap:8px;justify-content:center;padding:14px 0 4px}
.dots button{all:unset;cursor:pointer;width:8px;height:8px;border-radius:99px;background:#ffffff40;transition:all .25s}
.dots button[aria-current=true]{width:22px;background:#fff}
.title{text-align:center;font-weight:600;letter-spacing:.2px;text-transform:capitalize}
.status{font-size:12px;color:var(--dim);text-align:center;min-height:18px}
details{margin:6px 16px 14px}summary{cursor:pointer;color:var(--dim)}
.logs{display:grid;grid-template-columns:repeat(auto-fit,minmax(360px,1fr));gap:10px;margin-top:8px}
pre{margin:0;padding:10px;background:#0f1420;border-radius:10px;max-height:220px;overflow:auto;
 font:11.5px/1.45 ui-monospace,Consolas,monospace;white-space:pre-wrap;color:#d7deea}
.logname{font-size:12px;color:var(--dim);margin:0 0 3px}
</style></head><body>
<div class="bar">
 <div class="seg" id="phase"></div>
 <div class="seg" id="mode"></div>
 <div class="seg" id="source"></div>
</div>
<div class="stage"><div class="phone" id="phone"><div class="track" id="track"></div></div></div>
<div class="dots" id="dots"></div>
<div class="title" id="title"></div>
<div class="status" id="status">loading…</div>
<details id="logbox"><summary>Work logs</summary><div class="logs" id="logs"></div></details>
<script>
const S={page:0,phase:'day',mode:'ui',source:'installed',st:null};
const $=id=>document.getElementById(id);
function seg(el,key,items){el.innerHTML='';for(const [v,l] of items){const b=document.createElement('button');b.textContent=l;
 b.onclick=()=>{S[key]=v;render()};b.dataset.v=v;el.appendChild(b)}}
seg($('phase'),'phase',[['day','Day'],['dawn','Dawn'],['dusk','Dusk'],['night','Night']]);
seg($('mode'),'mode',[['ui','Real UI'],['art','Art'],['layout','Layout']]);
seg($('source'),'source',[['installed','Installed art'],['staged','Staged art']]);
function frame(page){const st=S.st;if(!st)return {};
 if(S.mode==='ui'){if(S.source==='staged'&&st.staged[st.art[page]])return {note:'Staged art is not in the build yet: switch to Art'};
  const f=st.snaps[`${page}-${S.phase}`];return f?{src:f.url+'?v='+f.mtime}:{note:st.rendering?'rendering…':'no render yet'}}
 const set=S.source==='staged'?st.staged:st.installed;const files=set[st.art[page]]||{};const f=files[S.phase];
 return f?{src:f.url+'?v='+f.mtime,staged:S.source==='staged'}:{note:`no ${S.source} art for ${st.art[page]}`}}
function slide(page){const f=frame(page);const ov=S.mode==='layout'?'<div class="ov"><div class="hero"></div>'+[4,35,66].map(l=>`<div class="card" style="left:${l}%"></div>`).join('')+'</div>':'';
 return `<div class="slide">${f.src?`<img src="${f.src}" alt="">`:`<div class="empty">${f.note||''}</div>`}${ov}${f.staged?'<span class="badge">staged</span>':''}</div>`}
let lastKey='';
function render(){const st=S.st;if(!st)return;const pages=st.pages;
 for(const k of ['phase','mode','source'])for(const b of $(k).children)b.setAttribute('aria-pressed',b.dataset.v===S[k]);
 const key=JSON.stringify([S.phase,S.mode,S.source,pages.map(p=>frame(p).src||frame(p).note)]);
 if(key!==lastKey){$('track').innerHTML=pages.map(slide).join('');lastKey=key}
 $('track').style.transform=`translateX(${-S.page*100}%)`;
 $('dots').innerHTML='';pages.forEach((p,i)=>{const b=document.createElement('button');b.title=p;b.setAttribute('aria-current',i===S.page);b.onclick=()=>go(i);$('dots').appendChild(b)});
 $('title').textContent=pages[S.page];
 $('status').textContent=st.rendering?`Rebuilding and rendering… (${st.rendering})`:(st.error?'Last build failed: see Work logs':`Rendered ${new Date(st.rendered).toLocaleTimeString()}`)}
function go(i){const n=S.st?S.st.pages.length:1;S.page=(i+n)%n;render()}
addEventListener('keydown',e=>{if(e.key==='ArrowRight')go(S.page+1);else if(e.key==='ArrowLeft')go(S.page-1);
 else if('1234'.includes(e.key)){S.phase=['day','dawn','dusk','night'][+e.key-1];render()}});
// Drag/swipe like the phone.
let x0=null,dx=0;const ph=$('phone'),tr=$('track');
ph.addEventListener('pointerdown',e=>{x0=e.clientX;dx=0;ph.setPointerCapture(e.pointerId);ph.classList.add('drag');tr.classList.add('drag')});
ph.addEventListener('pointermove',e=>{if(x0===null)return;dx=e.clientX-x0;tr.style.transform=`translateX(calc(${-S.page*100}% + ${dx}px))`});
function end(){if(x0===null)return;ph.classList.remove('drag');tr.classList.remove('drag');const w=ph.clientWidth;
 if(Math.abs(dx)>w*.18)go(S.page+(dx<0?1:-1));else render();x0=null}
ph.addEventListener('pointerup',end);ph.addEventListener('pointercancel',end);
async function tick(){try{S.st=await (await fetch('/api/state',{cache:'no-store'})).json()}catch(e){$('status').textContent='preview server stopped';return}
 render();const box=$('logs');for(const l of S.st.logs){const id='l-'+l.name.replace(/\W/g,'_');let el=document.getElementById(id);
  if(!el){el=document.createElement('div');el.id=id;el.innerHTML='<p class="logname"></p><pre></pre>';box.appendChild(el)}
  el.querySelector('.logname').textContent=l.name;const pre=el.querySelector('pre');const stick=pre.scrollTop+pre.clientHeight>=pre.scrollHeight-8;
  if(pre.textContent!==l.tail){pre.textContent=l.tail;if(stick)pre.scrollTop=pre.scrollHeight}}}
tick();setInterval(tick,2000);
</script></body></html>"""


def scan(folder: Path | None, prefix: str) -> dict:
    found: dict = {}
    if folder is None or not folder.is_dir():
        return found
    for path in folder.iterdir():
        match = NAME.match(path.name)
        if not match:
            continue
        page, phase = match.group(1), match.group(2) or "day"
        found.setdefault(page, {})[phase] = {
            "url": f"/img/{prefix}/{path.name}",
            "mtime": int(path.stat().st_mtime * 1000),
        }
    for phases in found.values():
        if "day" in phases:
            for phase in PHASES:
                phases.setdefault(phase, phases["day"])
    return found


def tail(path: Path, lines: int = 40) -> str:
    try:
        text = path.read_text(encoding="utf-8", errors="replace")
    except OSError as error:
        return f"(cannot read: {error.strerror})"
    text = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", text)
    return "\n".join(text.splitlines()[-lines:])


def newest(folder: Path) -> float:
    latest = 0.0
    for dirpath, _dirs, files in os.walk(folder):
        for name in files:
            if name.endswith((".slint", ".rs", ".png", ".ttf")):
                try:
                    latest = max(latest, os.path.getmtime(os.path.join(dirpath, name)))
                except OSError:
                    pass
    return latest


class Renderer:
    """Rebuilds glance-preview when the app's UI or source changes and renders every page."""

    def __init__(self, snaps: Path, data_dir: Path, log: Path | None) -> None:
        self.snaps, self.data_dir, self.log = snaps, data_dir, log
        self.rendering = ""
        self.error = False
        self.rendered = 0
        self.seen = -1.0
        snaps.mkdir(parents=True, exist_ok=True)
        data_dir.mkdir(parents=True, exist_ok=True)
        threading.Thread(target=self.loop, daemon=True).start()

    def write_log(self, text: str) -> None:
        if self.log is not None:
            with self.log.open("a", encoding="utf-8") as handle:
                handle.write(text)

    def loop(self) -> None:
        while True:
            stamp = max(newest(UI), newest(SRC))
            if stamp != self.seen:
                self.seen = stamp
                self.run()
            time.sleep(5)

    def run(self) -> None:
        self.rendering = "building"
        self.write_log(f"\n=== {time.strftime('%H:%M:%S')} rebuilding glance-preview ===\n")
        build = subprocess.run(
            ["cargo", "build", "-p", "glance-android", "--bin", "glance-preview"],
            cwd=ROOT, capture_output=True, text=True, errors="replace",
        )
        self.write_log((build.stderr or "")[-4000:])
        if build.returncode != 0:
            self.error, self.rendering = True, ""
            return
        self.error = False
        for page in PAGES:
            for phase in PHASES:
                self.rendering = f"{page} · {phase}"
                out = self.snaps / f"{page}-{phase}.png"
                result = subprocess.run(
                    [str(EXE), "--page", page, "--data-dir", str(self.data_dir),
                     "--at", f"2026-12-18T{AT[phase]}:00Z", "--snapshot", str(out)],
                    cwd=ROOT, capture_output=True, text=True, errors="replace",
                )
                if result.returncode != 0:
                    self.write_log(f"{page} {phase}: {result.stderr.strip()[-300:]}\n")
        self.rendering, self.rendered = "", int(time.time() * 1000)
        self.write_log(f"=== {time.strftime('%H:%M:%S')} rendered {len(PAGES) * 4} frames ===\n")


def make_handler(stage: Path | None, log_dir: Path | None, renderer: Renderer):
    folders = {"ui": UI, "stage": stage, "snap": renderer.snaps}

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_args) -> None:
            pass

        def send(self, code: int, body: bytes, kind: str) -> None:
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self) -> None:  # noqa: N802
            path = unquote(urlparse(self.path).path)
            if path in ("/", "/index.html"):
                self.send(200, HTML.encode(), "text/html; charset=utf-8")
            elif path == "/api/state":
                snaps = {}
                for file in renderer.snaps.glob("*.png"):
                    snaps[file.stem] = {"url": f"/img/snap/{file.name}",
                                        "mtime": int(file.stat().st_mtime * 1000)}
                logs = sorted(log_dir.glob("*.log")) if log_dir and log_dir.is_dir() else []
                state = {
                    "pages": PAGES,
                    "art": {page: ART.get(page, page) for page in PAGES},
                    "installed": scan(UI, "ui"),
                    "staged": scan(stage, "stage"),
                    "snaps": snaps,
                    "rendering": renderer.rendering,
                    "error": renderer.error,
                    "rendered": renderer.rendered,
                    "logs": [{"name": log.name, "tail": tail(log)} for log in logs],
                }
                self.send(200, json.dumps(state).encode(), "application/json")
            elif path.startswith("/img/"):
                parts = path.split("/", 3)
                folder = folders.get(parts[2]) if len(parts) == 4 else None
                name = parts[3] if len(parts) == 4 else ""
                file = folder / name if folder is not None and "/" not in name else None
                if file is None or not name.endswith(".png") or not file.is_file():
                    self.send(404, b"not found", "text/plain")
                    return
                self.send(200, file.read_bytes(), "image/png")
            else:
                self.send(404, b"not found", "text/plain")

    return Handler


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=8790)
    parser.add_argument("--stage", type=Path)
    parser.add_argument("--log-dir", type=Path)
    parser.add_argument("--data-dir", type=Path, default=ROOT / "target" / "preview-data")
    parser.add_argument("--snaps", type=Path, default=ROOT / "target" / "preview-snaps")
    args = parser.parse_args()
    log = args.log_dir / "preview-build.log" if args.log_dir else None
    renderer = Renderer(args.snaps, args.data_dir, log)
    server = ThreadingHTTPServer(("127.0.0.1", args.port), make_handler(args.stage, args.log_dir, renderer))
    print(f"Glance preview on http://127.0.0.1:{args.port}/", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
