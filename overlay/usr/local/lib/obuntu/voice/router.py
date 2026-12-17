"""Obuntu Voice router: decides what a spoken utterance is for, with no mode picking.

    route(text, ctx) -> dict
        kind     "text"     type it into the focused field (after optional cleanup)
                 "command"  do it / answer it (action: quick | ask | agent)
                 "wake"     only the wake phrase was said ("Hey Obuntu"): listen for the request
                 "stop"     stop / cancel
                 "ignore"   nothing usable (silence hallucination, empty)
        payload  the text to type, or the request with the wake phrase stripped
        action   for commands: {"type": "quick", "argv": [...], "say": "..."}
                              {"type": "ask", "question": "...", "local": "...answer or ''"}
                              {"type": "agent", "goal": "..."}
        reason   short human explanation, shown in the HUD and by `obuntu-voice route --dry-run`
        forced   True when a wake phrase / "type ..." decided it (no undo offered)
        score    rule score (-1 text .. +1 command)

Order: wake phrase / "type …" / "dictate …" force the decision, then fast rules
(imperative verbs + known apps and settings), then -- only when the rules are
unsure -- a tiny classification by a local model (`classify` callback), and last
the context default: type when a text field is focused, otherwise treat it as a
request to the computer.

Pure stdlib and side-effect free: safe to unit-test (see voice_tests.py).
"""
from __future__ import annotations

import re
from typing import Callable

# ---------------------------------------------------------------- wake phrase
# Whisper spells "Obuntu" many ways; "computer" is a wake word only when it is
# clearly addressed ("Computer, ..." or "Computer open ...").
_OBUNTU = r"(?:o|oh|a|uh)[\s-]?bunt(?:u|o|oo|ou)|obuntu|ubuntu|abuntu|obunto|o'buntu"
WAKE_RE = re.compile(
    rf"^\s*(?:(?:hey|hi|hello|okay|ok|yo)[\s,]+)?(?P<name>{_OBUNTU})\b[\s,.!:;-]*(?P<rest>.*)$",
    re.IGNORECASE | re.DOTALL,
)
COMPUTER_WAKE_RE = re.compile(
    r"^\s*(?:(?:hey|ok|okay)[\s,]+)?computer(?:[,.!:;]+\s*|\s+(?=(?:please\s+)?(?:open|launch|start|close|quit|turn|switch|search|show|find|go|mute|unmute|lock|take|set|play|pause|what|how|tell|check)\b))(?P<rest>.*)$",
    re.IGNORECASE | re.DOTALL,
)

FORCE_TEXT_RE = re.compile(
    r"^\s*(?:please\s+)?(?:type(?:\s+out)?|dictate|write\s+down|insert\s+text|enter\s+text)\b[\s,:]*(?P<rest>.+)$",
    re.IGNORECASE | re.DOTALL,
)
FORCE_COMMAND_RE = re.compile(r"^\s*(?:run\s+command|command|execute)\b[\s,:]*(?P<rest>.+)$", re.IGNORECASE | re.DOTALL)

STOP_WORDS = {"stop", "cancel", "abort", "never mind", "nevermind", "stop listening", "go to sleep",
              "that's all", "thats all", "nothing", "forget it"}

# Whisper's silence/noise hallucinations
HALLUCINATION_RE = re.compile(
    r"^(?:thanks? (?:you )?for watching.*|thank you\.?|you|bye\.?|\.+|subtitles? by.*|"
    r"please subscribe.*|music|\[?blank_audio\]?|\(?silence\)?|okay\.?|um+|uh+|hmm+)$",
    re.IGNORECASE,
)

# ---------------------------------------------------------------- vocabulary
COMMAND_VERBS = (
    "open", "launch", "start", "run", "close", "quit", "exit", "kill", "switch", "go", "navigate",
    "show", "hide", "find", "search", "google", "look", "play", "pause", "resume", "skip", "mute", "unmute",
    "turn", "set", "increase", "decrease", "raise", "lower", "enable", "disable", "toggle", "take",
    "lock", "restart", "reboot", "shutdown", "shut", "log", "sign", "install", "uninstall", "update", "upgrade",
    "minimize", "minimise", "maximize", "maximise", "fullscreen", "move", "resize", "focus", "scroll",
    "click", "select", "save", "create", "make", "delete", "remove", "rename", "connect", "disconnect",
    "pair", "remind", "check", "tell", "explain", "summarize", "summarise", "translate", "help", "empty",
    "screenshot", "record", "copy", "paste", "undo", "redo", "zoom", "split", "tile", "float", "pin",
    "bring", "put", "send", "reply", "email", "call", "join", "download", "upload", "share", "print",
    "dim", "brighten", "schedule",
)
# Verbs that are just as common at the start of dictated sentences
WEAK_VERBS = {"make", "send", "call", "put", "help", "take", "check", "tell", "start", "go", "look",
              "find", "move", "run", "save", "create", "copy", "reply", "email", "join", "share",
              "bring", "remind", "select", "explain", "summarize", "summarise", "translate", "schedule",
              "record", "print", "set", "update"}
QUESTION_WORDS = ("what", "what's", "whats", "how", "why", "when", "where", "who", "which", "is", "are",
                  "can", "could", "do", "does", "did", "will", "would", "should", "how's", "where's", "who's")

KNOWN_APPS = {
    "firefox", "brave", "chrome", "chromium", "zen", "browser", "web browser", "files", "file manager",
    "flea", "thunar", "nautilus", "terminal", "foot", "ghostty", "kitty", "settings", "system settings",
    "spotify", "code", "vs code", "vscode", "visual studio code", "cursor", "zed", "discord", "slack",
    "steam", "thunderbird", "email", "mail", "calculator", "obsidian", "signal", "telegram", "whatsapp",
    "libreoffice", "writer", "calc", "gimp", "inkscape", "vlc", "mpv", "music", "calendar", "notes",
    "text editor", "editor", "btop", "task manager", "system monitor", "app store", "software",
    "ai hub", "openwhispr", "1password", "bitwarden", "obs", "blender", "krita", "audacity",
    "t3 code", "claude", "codex", "gemini", "youtube", "github", "gmail",
}
SETTING_WORDS = (
    "dark mode", "light mode", "night light", "nightlight", "wifi", "wi-fi", "bluetooth", "volume",
    "brightness", "do not disturb", "dnd", "airplane mode", "aeroplane mode", "theme", "wallpaper",
    "power mode", "power saver", "performance mode", "battery saver", "microphone", "mic", "sound",
    "keyboard backlight", "screen", "display", "monitor", "workspace", "window", "dock", "top bar",
    "notifications", "caps lock", "vpn", "tailscale", "hotspot",
)
SYSTEM_NOUNS = (
    "cpu", "processor", "memory", "ram", "disk", "storage", "space", "battery", "my computer",
    "this computer", "this laptop", "my laptop", "network", "wifi", "ip address", "gpu", "temperature",
    "uptime", "updates", "processes", "fan", "kernel", "screen", "window", "apps", "running",
)
# Phrases that point at the thing on screen ("this window", "this page")
DEICTIC = ("this window", "that window", "this app", "this tab", "this page", "the window",
           "current window", "this workspace", "the screen", "my screen", "everything")
# Strong dictation signals
DICTATION_OPENERS = (
    "i ", "i'm", "i've", "i'd", "i'll", "we ", "we're", "we've", "my ", "our ", "dear", "hi ", "hello ",
    "thanks", "thank you", "so ", "and ", "but ", "also ", "the ", "this is", "it's", "it is", "there ",
    "just ", "sorry", "yes", "no ", "yeah", "okay so", "ok so", "lol", "haha", "sounds", "let's", "lets ",
    "as ", "if ", "because", "although", "however", "today", "yesterday", "tomorrow", "regarding",
    "please find", "best", "kind regards", "cheers", "hope", "looking forward",
)

TERMINAL_APPS = {"foot", "footclient", "ghostty", "kitty", "alacritty", "wezterm", "org.wezfurlong.wezterm",
                 "com.mitchellh.ghostty", "xterm", "konsole", "gnome-terminal", "terminal"}
EDITOR_APPS = {"code", "code-oss", "codium", "zed", "dev.zed.zed", "cursor", "obsidian", "gedit", "mousepad",
               "org.gnome.texteditor", "libreoffice", "libreoffice-writer", "neovide", "com.t3tools.t3code", "t3code"}
BROWSER_APPS = {"firefox", "brave-browser", "brave", "chromium", "google-chrome", "zen", "zen-browser",
                "app.zen_browser.zen", "microsoft-edge", "vivaldi-stable"}
CHAT_APPS = {"discord", "slack", "signal", "telegram", "telegramdesktop", "org.telegram.desktop", "whatsapp",
             "thunderbird", "element"}


def app_kind(cls: str) -> str:
    c = (cls or "").lower()
    if c in TERMINAL_APPS:
        return "terminal"
    if c in EDITOR_APPS or c.startswith("libreoffice"):
        return "editor"
    if c in BROWSER_APPS or "browser" in c:
        return "browser"
    if c in CHAT_APPS:
        return "chat"
    return "other" if c else "none"


def _norm(text: str) -> str:
    t = (text or "").replace("’", "'").strip()
    t = re.sub(r"\s+", " ", t)
    return t


def _low(text: str) -> str:
    t = _norm(text).lower()
    t = re.sub(r"[^a-z0-9'\s.\-%]", " ", t)
    t = re.sub(r"\.(?![a-z0-9])|(?<![a-z0-9])\.", " ", t)   # drop sentence dots, keep example.com / 1.5
    return re.sub(r"\s+", " ", t).strip()


def strip_wake(text: str) -> tuple[bool, str]:
    """Return (woken, rest). Recognises 'Hey Obuntu, ...', 'Obuntu ...', 'Computer, ...'."""
    t = _norm(text)
    m = WAKE_RE.match(t)
    if m:
        return True, m.group("rest").strip()
    m = COMPUTER_WAKE_RE.match(t)
    if m:
        return True, m.group("rest").strip()
    return False, t


# ---------------------------------------------------------------- quick actions
_URL_RE = re.compile(r"\b((?:https?://)?[a-z0-9-]+(?:\s?(?:\.|dot)\s?[a-z0-9-]+)*\s?(?:\.|dot)\s?(?:com|org|net|io|dev|uk|co\.uk|ai|app|gov|edu|me|tv)(?:/\S*)?)\b", re.I)


def _clean_target(s: str) -> str:
    s = re.sub(r"^(?:the|my|a|an|up)\s+", "", s.strip(" .,!?"), flags=re.I)
    s = re.sub(r"\s+(?:app|application|please|for me|now|window)$", "", s, flags=re.I)
    return s.strip(" .,!?")


def _url(s: str) -> str:
    u = re.sub(r"\s?dot\s?", ".", s.strip().lower())
    u = u.replace(" ", "")
    return u if u.startswith("http") else "https://" + u


def quick_action(payload: str) -> dict | None:
    """Map common requests straight to Obuntu commands (no AI needed). None = not a quick one."""
    low = _low(payload)
    low = re.sub(r"^(?:please|can you|could you|would you|will you)\s+", "", low)
    low = re.sub(r"\s+please$", "", low)

    def q(argv, say):
        return {"type": "quick", "argv": argv, "say": say}

    vol = "@DEFAULT_AUDIO_SINK@"
    m = re.match(r"^(?:switch to |turn on |enable |use |go )?(dark|light) (?:mode|theme)(?: on)?$", low) \
        or re.match(r"^(?:make it|make everything|go) (dark|light)(?:er)?$", low)
    if m:
        return q(["obuntu-theme-set", "--mode", m.group(1)], f"Switching to {m.group(1)} mode")
    m = re.match(r"^turn (on|off) (dark|light) mode$", low)
    if m:
        mode = m.group(2) if m.group(1) == "on" else ("light" if m.group(2) == "dark" else "dark")
        return q(["obuntu-theme-set", "--mode", mode], f"Switching to {mode} mode")
    if re.match(r"^toggle (?:dark|light) mode$", low):
        return q(["obuntu-theme-set", "--mode", "toggle"], "Switching dark/light mode")
    if re.match(r"^(?:turn (?:on|off) |toggle |switch (?:on|off) )?(?:the )?night ?light(?: on| off)?$", low):
        return q(["obuntu-toggle", "nightlight"], "Toggling night light")
    m = re.match(r"^(?:turn|switch) (?:the )?(?:volume|sound) (up|down)$", low) or re.match(r"^(?:volume|sound) (up|down)$", low) \
        or re.match(r"^(increase|raise|decrease|lower) (?:the )?(?:volume|sound)$", low)
    if m:
        up = m.group(1) in ("up", "increase", "raise")
        return q(["wpctl", "set-volume", "-l", "1.0", vol, "10%+" if up else "10%-"], "Volume up" if up else "Volume down")
    m = re.match(r"^set (?:the )?volume to (\d{1,3})(?: ?%| percent)?$", low)
    if m:
        pct = max(0, min(100, int(m.group(1))))
        return q(["wpctl", "set-volume", vol, f"{pct / 100:.2f}"], f"Volume {pct}%")
    m = re.match(r"^(mute|unmute)(?: (?:the )?(?:sound|audio|volume|speakers|computer))?$", low)
    if m:
        return q(["wpctl", "set-mute", vol, "1" if m.group(1) == "mute" else "0"], m.group(1).capitalize() + "d")
    m = re.match(r"^(mute|unmute) (?:the |my )?(?:microphone|mic)$", low) or re.match(r"^turn (off|on) (?:the |my )?(?:microphone|mic)$", low)
    if m:
        off = m.group(1) in ("mute", "off")
        return q(["wpctl", "set-mute", "@DEFAULT_AUDIO_SOURCE@", "1" if off else "0"], "Microphone muted" if off else "Microphone on")
    m = re.match(r"^(?:switch to |skip to |go to |play )(?:the )?(next|previous|last) (?:song|track)$", low)
    if m:
        cmd = "next" if m.group(1) == "next" else "previous"
        return q(["playerctl", cmd], "Next track" if cmd == "next" else "Previous track")
    m = re.match(r"^(pause|play|resume|stop|skip|next|previous)(?: (?:the )?(?:music|song|track|video|playback|media))?(?: song| track)?$", low)
    if m and (m.group(0) != m.group(1) or m.group(1) in ("pause", "resume", "skip")):
        cmd = {"pause": "pause", "stop": "pause", "play": "play", "resume": "play", "skip": "next", "next": "next",
               "previous": "previous"}[m.group(1)]
        return q(["playerctl", cmd], {"pause": "Paused", "play": "Playing", "next": "Next track", "previous": "Previous track"}[cmd])
    m = re.match(r"^(?:turn (on|off) |enable |disable |toggle )?(?:do not disturb|dnd)(?: mode)?(?: (on|off))?$", low)
    if m:
        st = m.group(1) or m.group(2) or ("off" if low.startswith("disable") else "on" if low.startswith("enable") else "toggle")
        return q(["obuntu-notify-ctl", "dnd", st], f"Do not disturb {st}")
    m = re.match(r"^make (?:the )?(?:screen|display) (brighter|darker|dimmer)$", low)
    if m:
        up = m.group(1) == "brighter"
        return q(["obuntu-osd", "brightness", "up" if up else "down"], "Brighter" if up else "Dimmer")
    m = re.match(r"^(?:turn |make )?(?:the )?(?:screen |display )?brightness (up|down)$", low) \
        or re.match(r"^(increase|raise|decrease|lower|dim) (?:the )?(?:screen |display )?(?:brightness|screen|display)$", low) \
        or re.match(r"^(brighten|dim) (?:the )?(?:screen|display)$", low)
    if m:
        up = m.group(1) in ("up", "increase", "raise", "brighten")
        return q(["obuntu-osd", "brightness", "up" if up else "down"], "Brighter" if up else "Dimmer")
    m = re.match(r"^(?:turn|switch) (on|off) (?:the )?(wifi|wi-fi|bluetooth)$", low) or re.match(r"^(?:turn|switch) (?:the )?(wifi|wi-fi|bluetooth) (on|off)$", low) \
        or re.match(r"^(enable|disable) (?:the )?(wifi|wi-fi|bluetooth)$", low)
    if m:
        a, b = m.group(1), m.group(2)
        state, dev = (a, b) if a in ("on", "off", "enable", "disable") else (b, a)
        on = state in ("on", "enable")
        if dev == "bluetooth":
            return q(["bluetoothctl", "power", "on" if on else "off"], f"Bluetooth {'on' if on else 'off'}")
        return q(["nmcli", "radio", "wifi", "on" if on else "off"], f"Wi-Fi {'on' if on else 'off'}")
    if re.match(r"^lock (?:the |my )?(?:screen|computer|laptop|pc)$|^lock$", low):
        return q(["loginctl", "lock-session"], "Locking the screen")
    m = re.match(r"^take (?:a )?screenshot(?: of (?:the |this )?(window|screen|monitor|region|area))?$", low)
    if m:
        what = {"window": "window", "screen": "monitor", "monitor": "monitor"}.get(m.group(1) or "", "region")
        return q(["obuntu-capture", what], "Taking a screenshot")
    if re.match(r"^(?:close|quit|exit|kill) (?:this|the|current|that)(?: (?:window|app|application|program))?$|^close (?:it|window)$", low):
        return q(["hyprctl", "dispatch", "killactive"], "Closing this window")
    if re.match(r"^(?:make (?:this|it|the window) )?(?:full ?screen|maximi[sz]e)(?: (?:this|the)(?: window)?| it)?$|^(?:full ?screen|maximi[sz]e) (?:this|the) window$", low):
        return q(["hyprctl", "dispatch", "fullscreen", "1"], "Maximising")
    if re.match(r"^(?:float|unfloat|toggle floating(?: on)?)(?: this| the)?(?: window)?$", low):
        return q(["hyprctl", "dispatch", "togglefloating"], "Toggling floating")
    m = re.match(r"^(?:go to |switch to |show )?workspace (\d|one|two|three|four|five|six|seven|eight|nine)$", low)
    if m:
        n = {"one": 1, "two": 2, "three": 3, "four": 4, "five": 5, "six": 6, "seven": 7, "eight": 8, "nine": 9}.get(m.group(1), m.group(1))
        return q(["hyprctl", "dispatch", "workspace", str(n)], f"Workspace {n}")
    m = re.match(r"^(?:search (?:the web |the internet |online |google |youtube )?for|google|look up|search) (.+?)(?: (?:online|on the web|on google))?$", low)
    if m and m.group(1).strip():
        qtext = m.group(1).strip()
        import urllib.parse
        if re.search(r"\bsearch youtube for\b", low):
            url = "https://www.youtube.com/results?search_query=" + urllib.parse.quote_plus(qtext)
        else:
            url = "https://duckduckgo.com/?q=" + urllib.parse.quote_plus(qtext)
        return q(["obuntu-computer", "open-url", url], f"Searching for {qtext}")
    m = re.match(r"^(?:go to|open|navigate to|browse to|visit) (.+)$", low)
    if m:
        mu = _URL_RE.fullmatch(m.group(1).strip())
        if mu:
            u = _url(mu.group(1))
            return q(["obuntu-computer", "open-url", u], f"Opening {u}")
    m = re.match(r"^(?:start|begin|create|open|make|new) (?:an? |new )*(?:ai |coding |code )?thread(?: to| for| that| about|:)? (.+)$", low)
    if m and m.group(1).strip():
        goal = m.group(1).strip()        # Obuntu AI threads: routed, runs in the background
        return q(["obuntu-ai", "threads", "new", "--prompt", goal, "--open", "--json"], "Starting an AI thread")
    m = re.match(r"^(?:close|quit|exit) (.+)$", low)
    if m:
        target = _clean_target(m.group(1))
        if target and len(target.split()) <= 3:
            rx = "(?i)" + re.escape(target.replace(" ", ""))
            return q(["hyprctl", "dispatch", "closewindow", f"class:{rx}"], f"Closing {target}")
    m = re.match(r"^(?:open|launch|start|run|switch to|bring up|show me|show) (.+)$", low)
    if m:
        target = _clean_target(m.group(1))
        if target in KNOWN_APPS or target and len(target.split()) <= 2 and not re.search(r"\b(?:how|file|folder|document|that|it)\b", target):
            return q(["obuntu-computer", "open-app", target], f"Opening {target}")
    return None


_TIME_RE = re.compile(r"^(?:what(?:'s| is) the time|what time is it|what(?:'s| is) the date|what(?:'s| is) today(?:'s date)?|what day is it)(?: today| now)?$")


def ask_or_agent(payload: str) -> dict:
    low = _low(payload)
    first = low.split(" ", 1)[0] if low else ""
    if _TIME_RE.match(low):
        return {"type": "ask", "question": payload, "local": "time"}
    if first in QUESTION_WORDS or payload.strip().endswith("?") or re.match(r"^(?:tell me|explain|summari[sz]e|translate|define|how do i|how to)\b", low):
        return {"type": "ask", "question": payload, "local": ""}
    return {"type": "agent", "goal": payload}


# ---------------------------------------------------------------- scoring
def score_command(text: str, ctx: dict) -> tuple[float, str]:
    """Rule score: +1 = surely a computer request, -1 = surely dictation."""
    low = re.sub(r"^(?:(?:um+|uh+|er+m?|ah+|so|okay|ok|well)[\s,]+)+", "", _low(text)) or _low(text)
    if not low:
        return 0.0, "empty"
    words = low.split()
    n = len(words)
    first = words[0]
    s = 0.0
    why = []
    qa = quick_action(text)
    if qa:
        return 0.95, "matches a built-in action"
    has_app = any(re.search(rf"\b{re.escape(a)}\b", low) for a in KNOWN_APPS)
    has_setting = any(k in low for k in SETTING_WORDS)
    has_system = any(re.search(rf"\b{re.escape(k)}\b", low) for k in SYSTEM_NOUNS)
    deictic = any(k in low for k in DEICTIC)
    lead = re.sub(r"^(?:please|can you|could you|would you|will you|hey)\s+", "", low)
    lv = lead.split(" ", 1)[0]
    if lv in COMMAND_VERBS:
        s += 0.35 if lv in WEAK_VERBS else 0.55
        why.append(f"starts with '{lv}'")
        if lead != low:
            s += 0.15
            why.append("polite request")
    if lv in COMMAND_VERBS and (has_app or has_setting or deictic):
        s += 0.35 + (0.15 if deictic else 0.0)
        why.append("names an app/setting" if not deictic else "points at this window/app")
    if first in QUESTION_WORDS or text.strip().endswith("?"):
        if has_system or deictic or re.search(r"\b(?:my|this) (?:computer|laptop|pc|machine|system)\b", low):
            s += 0.8
            why.append("question about this computer")
        else:
            s += 0.1
            why.append("question")
    if any(low.startswith(o) for o in DICTATION_OPENERS):
        s -= 0.6
        why.append("reads like a sentence")
    if n > 14:
        s -= 0.45
        why.append("long")
    elif n > 9 and s < 0.6:
        s -= 0.15
    if len(re.findall(r"[.!?](?:\s|$)", _norm(text))) >= 2:
        s -= 0.35
        why.append("several sentences")
    if re.search(r"\b(?:you know|i think|i was|i am|we should|let me know|kind regards|thanks)\b", low):
        s -= 0.3
    return max(-1.0, min(1.0, s)), ", ".join(why) or "no strong signal"


def default_for_context(ctx: dict) -> str:
    return "text" if ctx.get("editable") else "command"


def route(text: str, ctx: dict | None = None,
          classify: Callable[[str, dict], str | None] | None = None, use_model: bool = True) -> dict:
    """use_model=False: never call the quick-command model (voice/onekey.py reads it itself, once)."""
    ctx = dict(ctx or {})
    ctx["_no_model"] = not use_model
    ctx.setdefault("app_kind", app_kind(ctx.get("app", "")))
    raw = _norm(text)
    base = {"payload": raw, "action": None, "forced": False, "score": 0.0, "text": raw}
    low = _low(raw).strip(" .")
    if not low or HALLUCINATION_RE.match(low):
        return {**base, "kind": "ignore", "reason": "no words"}

    woken, rest = strip_wake(raw)
    if woken:
        if not _low(rest):
            return {**base, "kind": "wake", "payload": "", "forced": True, "reason": "wake phrase"}
        m = FORCE_TEXT_RE.match(rest)
        if m:
            return {**base, "kind": "text", "payload": m.group("rest").strip(), "forced": True,
                    "reason": "wake phrase + 'type'"}
        if _low(rest) in STOP_WORDS:
            return {**base, "kind": "stop", "payload": "", "forced": True, "reason": "stop"}
        return _command(rest, base, forced=True, reason="wake phrase", use_model=not ctx["_no_model"])
    if ctx.get("wake_required"):
        # Hands-free listening: anything not addressed to Obuntu is ignored
        return {**base, "kind": "ignore", "reason": "not addressed to Obuntu"}

    if low in STOP_WORDS:
        return {**base, "kind": "stop", "payload": "", "forced": True, "reason": "stop"}
    m = FORCE_TEXT_RE.match(raw)
    if m:
        return {**base, "kind": "text", "payload": m.group("rest").strip(), "forced": True, "reason": "said 'type'/'dictate'"}
    m = FORCE_COMMAND_RE.match(raw)
    if m:
        return _command(m.group("rest").strip(), base, forced=True, reason="said 'command'", use_model=not ctx["_no_model"])

    s, why = score_command(raw, ctx)
    base["score"] = round(s, 2)
    editable = bool(ctx.get("editable"))
    # A focused text box makes typing likelier; no text box makes commands likelier
    hi, lo = (0.75, -0.25) if editable else (0.3, -0.45)
    if ctx.get("app_kind") == "terminal" and editable:
        hi = 0.85            # in a terminal "open the log file" is probably a shell intent to type
    if s >= hi:
        return _command(raw, base, reason=why, use_model=not ctx["_no_model"])
    if s <= lo:
        return {**base, "kind": "text", "reason": why}
    if classify is not None:
        try:
            verdict = classify(raw, ctx)
        except Exception:  # noqa: BLE001
            verdict = None
        if verdict in ("text", "command"):
            if verdict == "command":
                return _command(raw, base, reason=f"{why}; model says command", use_model=not ctx["_no_model"])
            return {**base, "kind": "text", "reason": f"{why}; model says text"}
    if default_for_context(ctx) == "command":
        return _command(raw, base, reason=f"{why}; no text box focused", use_model=not ctx["_no_model"])
    return {**base, "kind": "text", "reason": f"{why}; text box focused"}


# Optional fast command model (voice/s1.py: S1 suggest). Callers that want it set
# QUICK_MODEL = s1.suggest; tests leave it None so this module stays pure.
QUICK_MODEL: Callable[[str], dict | None] | None = None


_MULTI_RE = re.compile(r"\b(?:and|then|after(?:wards)?|also|but|so|saying|that says|tell(?:ing)?)\b|[,;]", re.I)
_STOP_SESSION_RE = re.compile(r"^(?:ok(?:ay)?[ ,]+)?(?:stop listening|that'?s (?:all|it)|thanks?(?: you)?|thank you|"
                              r"never ?mind|go to sleep|i'?m done|done|bye|goodbye|cancel)[.! ]*$", re.I)


def instant_action(text: str) -> dict | None:
    """A one-shot Obuntu action that can run the moment the phrase ends (volume, brightness,
    media, workspaces, open an app...). None when the words could be part of a longer
    request, so a pause never splits "message Sam ... saying I'm late" into pieces."""
    _woken, rest = strip_wake(text)
    payload = (rest or text or "").strip().rstrip(".!?")
    low = _low(payload)
    if not low or len(low.split()) > 9 or _MULTI_RE.search(low):
        return None
    action = quick_action(payload)
    if action is None and QUICK_MODEL is not None:
        try:
            action = QUICK_MODEL(payload)
        except Exception:  # noqa: BLE001
            action = None
    if action and action.get("type") == "quick" and action.get("argv"):
        return action
    return None


_EARLY_RE = re.compile(r"^(?:please |can you |could you |i need you to |go and )?(?:message|send|text|email|e-mail|tell|ping|"
                       r"reply|order|buy|book|post|tweet|share|go to|find|look up|search for|download|write|"
                       r"schedule|set up a (?:call|meeting)|call)\b", re.I)


def early_task(text: str) -> bool:
    """A Pilot task worth starting before the person finishes talking: it opens with an action
    verb ("message Sam on Teams ...", "order me ...", "go to the shop ..."), is long enough to know
    where to start, and is not a quick command or a question. Pilot holds before writing or
    sending until they stop, and later words refine it."""
    _woken, rest = strip_wake(text)
    low = _low(rest or text)
    if len(low.split()) < 3 or not _EARLY_RE.match(low) or instant_action(low):
        return False
    return ask_or_agent(low).get("type") == "agent"


def ends_session(text: str) -> bool:
    """'thanks', 'that's all', 'stop listening': close the follow-up window."""
    _woken, rest = strip_wake(text)
    return bool(_STOP_SESSION_RE.match((rest or text or "").strip()))


def _command(payload: str, base: dict, forced: bool = False, reason: str = "", use_model: bool = True) -> dict:
    payload = payload.strip().rstrip(".")
    action = quick_action(payload)
    if action is None and QUICK_MODEL is not None and use_model:
        try:
            action = QUICK_MODEL(payload)
        except Exception:  # noqa: BLE001
            action = None
    action = action or ask_or_agent(payload)
    return {**base, "kind": "command", "payload": payload, "action": action, "forced": forced, "reason": reason}


CLASSIFY_PROMPT = (
    "You sort voice input on a Linux desktop. Reply with exactly one word.\n"
    "COMMAND = the user is asking the computer to do something or to answer a question "
    "(open/close apps, change settings, search, questions about the computer or the world).\n"
    "TEXT = the user is dictating words to be typed into a document, message or text box.\n"
    "Focused app: {app} ({kind}); a text box is {focus}.\n"
    "<utterance>{text}</utterance>\nAnswer COMMAND or TEXT:"
)


def parse_classification(reply: str) -> str | None:
    r = (reply or "").strip().upper()
    r = re.sub(r"<THINK>.*?</THINK>", "", r, flags=re.S)
    if "COMMAND" in r and "TEXT" not in r:
        return "command"
    if "TEXT" in r and "COMMAND" not in r:
        return "text"
    m = re.search(r"\b(COMMAND|TEXT)\b", r)
    return m.group(1).lower() if m else None
