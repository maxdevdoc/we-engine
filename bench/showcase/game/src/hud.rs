//! HUD and the two extra touch buttons (interact, weather), as DOM elements over the canvas.
//! The engine has no text/UI API and its touch UI has no game-defined buttons, so this is a small script
//! installed from Rust (`js_sys::eval`); natively the HUD is a log line.
use crate::combat::{Fight, MAX_HP};
use crate::{Game, WEATHERS};
use we::prelude::*;

#[derive(Default, Clone, Copy)]
pub struct Buttons {
    pub interact: bool,
    pub weather: bool,
}

#[cfg(target_arch = "wasm32")]
const INSTALL: &str = r#"(function(){
if(window.__nc)return 1;
var q=new URLSearchParams(location.search),touch=('ontouchstart' in window)||navigator.maxTouchPoints>0||q.get('touchui')==='1';
var css=document.createElement('style');
css.textContent='.nc{position:fixed;pointer-events:none;color:#f3e6cf;font:600 15px -apple-system,system-ui,sans-serif;text-shadow:0 1px 4px #000,0 0 2px #000;z-index:5}'
+'#nc-top{top:max(10px,env(safe-area-inset-top));left:50%;transform:translateX(-50%);white-space:nowrap;background:rgba(10,8,6,.45);padding:6px 14px;border-radius:16px}'
+'#nc-prompt{bottom:22%;left:50%;transform:translateX(-50%);white-space:nowrap;font-size:17px}'
+'#nc-msg{top:30%;left:0;right:0;text-align:center;font-size:30px;font-weight:700;color:#ffd9a0;opacity:0;transition:opacity 1.2s}'
+'#nc-help{bottom:max(8px,env(safe-area-inset-bottom));left:50%;transform:translateX(-50%);font-size:12px;font-weight:400;opacity:.7;white-space:nowrap}'
+'.nc-btn{position:fixed;z-index:6;width:64px;height:64px;border-radius:50%;border:2px solid rgba(255,220,170,.55);background:rgba(20,14,8,.45);color:#ffe2b5;font:700 15px -apple-system,system-ui,sans-serif;touch-action:none;-webkit-user-select:none;user-select:none;display:flex;align-items:center;justify-content:center}'
+'#nc-e{right:max(18px,env(safe-area-inset-right));bottom:46%}#nc-w{right:max(18px,env(safe-area-inset-right));top:max(14px,env(safe-area-inset-top));font-size:12px}'
+'.nc-btn.hot{border-color:#ffb347;background:rgba(120,60,10,.6)}';
document.head.appendChild(css);
function el(id,cls,tag){var e=document.createElement(tag||'div');e.id=id;e.className=cls;document.body.appendChild(e);return e;}
var top=el('nc-top','nc'),prompt=el('nc-prompt','nc'),msg=el('nc-msg','nc'),help=el('nc-help','nc');
var n=window.__nc={e:0,w:0};
if(touch){
  var be=el('nc-e','nc-btn'),bw=el('nc-w','nc-btn');be.textContent='USE';
  function press(b,k){b.addEventListener('pointerdown',function(ev){ev.preventDefault();ev.stopPropagation();n[k]=1;});
    ['touchstart','touchmove','touchend'].forEach(function(t){b.addEventListener(t,function(ev){ev.stopPropagation();ev.preventDefault();},{passive:false});});}
  press(be,'e');press(bw,'w');n.be=be;n.bw=bw;
}else{help.textContent='WASD move · mouse look · Shift run · Space jump · E use · left mouse / J attack · right mouse / K block · 1-4 weather';}
n.set=function(t,p,m,w){top.textContent=t;prompt.textContent=p?(touch?p:'E — '+p):'';msg.textContent=m;msg.style.opacity=m?1:0;
  if(n.be){n.be.classList.toggle('hot',!!p);n.bw.textContent=w;}};
n.take=function(){var r=n.e|(n.w<<1);n.e=0;n.w=0;return r;};
return 1;})()"#;

/// Touch buttons pressed since the last call (always empty natively).
pub fn poll() -> Buttons {
    #[cfg(target_arch = "wasm32")]
    {
        let bits = js_sys::eval("window.__nc?window.__nc.take():0").ok().and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;
        return Buttons { interact: bits & 1 != 0, weather: bits & 2 != 0 };
    }
    #[allow(unreachable_code)]
    Buttons::default()
}

/// What the HUD shows right now, read back from the page (`?selftest=1` puts it in the run report).
pub fn dom_text() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        let js = "(function(){var q=function(i){var e=document.getElementById(i);return e?e.textContent:'-'};return q('nc-top')+' | '+q('nc-prompt')+' | '+q('nc-msg')+' | buttons '+document.querySelectorAll('.nc-btn').length})()";
        return js_sys::eval(js).ok().and_then(|v| v.as_string()).unwrap_or_default();
    }
    #[allow(unreachable_code)]
    String::new()
}

/// Firewood count, weather name, the prompt for what E would do, and the end message.
pub fn update(game: Res<Game>, fight: Res<Fight>, ready: Res<SceneReady>, mut last: Local<String>) {
    if !ready.0 {
        return;
    }
    let top = if game.fed >= 5 {
        format!("Fire is roaring · {}", WEATHERS[game.weather])
    } else if game.carried > 0 {
        format!("Firewood {}/5 · carrying {} · {}", game.fed, game.carried, WEATHERS[game.weather])
    } else {
        format!("Firewood {}/5 · {}", game.fed, WEATHERS[game.weather])
    };
    let hp = fight.hp.clamp(0, MAX_HP) as usize;
    let top = format!("{}{} · {top}", "♥".repeat(hp), "♡".repeat(MAX_HP as usize - hp));
    let msg = match game.won {
        _ if fight.dead => "The spiders got you",
        Some(t) if t < 9.0 => "You made it through the night",
        _ if game.fed == 0 && game.carried == 0 && game.prompt.is_empty() => "The fire is dying — find firewood",
        _ => "",
    };
    let line = format!("window.__nc&&window.__nc.set({:?},{:?},{:?},{:?})", top, game.prompt, msg, WEATHERS[game.weather]);
    if *last == line {
        return;
    }
    #[cfg(target_arch = "wasm32")]
    {
        if last.is_empty() {
            let _ = js_sys::eval(INSTALL);
        }
        let _ = js_sys::eval(&line);
    }
    #[cfg(not(target_arch = "wasm32"))]
    println!("[hud] {top} | {} | {msg}", game.prompt);
    *last = line;
}
