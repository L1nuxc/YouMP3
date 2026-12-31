"""Exercise the local WebView UI against a simulated controller. No audio or hardware."""
from playwright.sync_api import sync_playwright
from pathlib import Path
import shutil
root = Path(__file__).resolve().parent / 'app/src/main/assets'
out = root.parents[2] / 'build/reports/screens'
out.mkdir(parents=True, exist_ok=True)
with sync_playwright() as pw:
    b=pw.chromium.launch(executable_path=shutil.which('chromium'))
    p=b.new_page(viewport={'width':390,'height':844},has_touch=True,is_mobile=True)
    errors=[]
    p.on('pageerror',lambda e: errors.append(str(e)))
    p.route('**/*',lambda route:route.fulfill(path=root/route.request.url.split('/')[-1]) if route.request.url.startswith('https://appassets.androidplatform.net/') else route.abort())
    p.add_init_script('window.events=[]; window.Phone={post(s){events.push(JSON.parse(s))}}')
    p.goto('https://appassets.androidplatform.net/index.html')
    def shot(name):
        p.wait_for_timeout(560)
        p.screenshot(path=out/(name+'.png'))
    def click(a):
        p.locator('[data-a="'+a+'"]:visible').last.click(timeout=12000)
    def send(t,data): p.evaluate('m=>receive(m)',{'type':t,'data':data})
    shot('first')
    assert p.evaluate('events.at(-1).action') == 'ready'
    click('go:1')
    click('provider:yandex')
    p.locator('input').fill('white noise')
    p.wait_for_timeout(580)
    assert p.evaluate("events.at(-1).kind")=='yandex'
    send('results',dict(seq=p.evaluate('events.at(-1).seq'),suggestions=[dict(title='noise',artist='white',art='')]))
    click('lookup:0')
    assert p.evaluate("events.at(-1).kind")=='track'
    p.wait_for_timeout(430)
    t=[dict(id='audius:92VY6yO',title='tv-white-noise-152056',artist='Sound effects',seconds=15,art=''),dict(id='audius:aBc',title='A & B <test> | "2026" 🎸',artist='Duo',seconds=201,art='')]
    send('results',dict(seq=p.evaluate('events.at(-1).seq'),tracks=t))
    shot('find')
    click('play:0')
    assert p.evaluate('events.at(-1).action')=='play'
    state=dict(tracks=t,index=0,ms=5000,duration=15000,playing=True,repeat=0,shuffle=False)
    send('player',state)
    send('device','realme C67')
    click('go:0')
    shot('home')
    rect = p.locator('#mini').bounding_box()
    y = rect['y'] + rect['height'] / 2
    p.mouse.move(160,y)
    p.mouse.down()
    p.mouse.move(42,y,steps=4)
    p.mouse.up()
    assert p.evaluate('events.at(-1).action')=='next'
    p.wait_for_timeout(350)
    click('expand')
    shot('big')
    click('repeat')
    assert p.evaluate("events.at(-1).action")=='repeat'
    click('shuffle')
    assert p.evaluate("events.at(-1).action")=='shuffle'
    click('like:')
    assert p.evaluate("events.at(-1).action")=='rate'
    click('devices')
    shot('devices')
    click('dismiss')
    click('queue')
    click('select:1')
    assert p.evaluate('events.at(-1).index')==1
    click('lyrics')
    click('genius')
    click('close')
    p.locator('#seek').press('ArrowRight')
    assert p.evaluate('events.at(-1).action')=='seek'
    click('close')
    click('go:3')
    send('update',dict(version='0.1.1',status='Установлена последняя версия',ready=False))
    shot('settings')
    for w,h in [(320,600),(360,710),(412,880)]:
        p.set_viewport_size(dict(width=w,height=h))
        click('go:0')
        p.wait_for_timeout(340)
        assert p.locator('main').evaluate("e => e.scrollHeight === e.clientHeight"), (w, h)
        if w==320:shot('small')
        click('expand')
        assert p.locator('#big').evaluate("e => e.scrollHeight === e.clientHeight"), (w, h)
        click('close')
    print('errors',errors)
    assert not errors
