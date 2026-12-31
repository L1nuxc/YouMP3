import {WaveVisualizer} from './ym-wave.js'
import {coverPalette, neutralPalette} from './ym-palette.js'
import {syncTabPill} from './ym-tab-pill.js'
import {mountCoverParallax} from './ym-cover-parallax.js'

const $ = q => document.querySelector(q)
const $$ = q => [...document.querySelectorAll(q)]
const send = (action, data={}) => Phone.post(JSON.stringify({action,...data}))
const esc = s => String(s ?? '').replaceAll('&','&amp;').replaceAll('<','&lt;')
    .replaceAll('>','&gt;').replaceAll('"','&quot;').replaceAll("'","&#39;")
const icon = name => `<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><use href="#${name}"/></svg>`
const phone = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><rect x="6" y="2" width="12" height="20" rx="2.6"/><path d="M11 18.5h2"/></svg>'
const broken = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 3l18 18M6 6a5 5 0 0 0-2 8l8 7 3-3M10 5l2 2 1-1a5 5 0 0 1 8 7l-2 2"/></svg>'
const btn = (act,body,cls='',label='') => `<button data-a="${act}" class="${cls}" ${label?'aria-label="'+esc(label)+'"':''}>${body}</button>`
const ic = (act,name,label,cls='') => btn(act,icon(name),'ic '+cls,label)
const copy = (title,detail) => `<span class="copy"><b>${esc(title)}</b><small>${esc(detail)}</small></span>`
const cover = (t,cls='') => `<img alt="" class="${cls}" src="${esc(t.art || 'logo.svg')}">`
const thumb = t => `<span class="thumb">${cover(t)}</span>`
const fmt = s => Math.floor(s/60)+':'+String(Math.floor(s%60)).padStart(2,'0')
const count = n => n+' '+(n%100>=11 && n%100<=14?'треков':({1:'трек',2:'трека',3:'трека',4:'трека'}[n%10]||'треков'))
const pages = ['Главная','Поиск','Библиотека','Настройки']
const navIcons = ['house','search','library-big','settings']
const categories = {track:'Треки',list:'Плейлисты',album:'Альбомы',artist:'Артисты'}
const quickTiles = [['list','Плейлист','list-music'],['album','Альбом','disc-3'],['artist','Артист','circle-user-round']]
let library = {likes:[],dislikes:[],history:[],recent:{}}
let player = {tracks:[],index:0,ms:0}, device = 'Этот телефон', update = {}
let page = 0, group = 'history', wave, palette = neutralPalette, preset = 'wave'
const providers = {track:'Audius',yandex:'Яндекс Музыка',apple:'Apple Music'}
let provider='track'
let query = '', kind = 'track', seq = 0, pending, answer, collection, timer, toastTimer
let full = false, textMode = false, sheetType = '', dragging = false
let rows = [], swipe
const current = () => player.tracks[player.index]
const liked = t => library.likes.some(item => item.id === t.id)
const hidden = t => library.dislikes.some(item => item.id === t.id)
const heart = (t,i='') => ic('like:'+i,'heart',liked(t)?'Убрать из любимого':'В любимое','like-button '+(liked(t)?'liked':''))
const playButton = (action='toggle',cls='filled toggle') => ic(action,player.playing?'pause':'play',player.playing?'Пауза':'Слушать',cls)

function toast(message) {
    clearTimeout(toastTimer)
    $('#toast').textContent = message
    $('#toast').hidden = false
    toastTimer = setTimeout(()=>$('#toast').hidden=true,3600)
}
function select(selector,index,animate=true) {
    $$(selector+' button').forEach((el,i)=>el.classList.toggle('active',i===index))
    syncTabPill($(selector),animate)
}
function list(tracks,queue=false) {
    if (!queue) rows = tracks
    return tracks.map((t,i)=>`<div class="row ${t.id===current()?.id?'current':''}">
        ${btn((queue?'select:':'play:')+i,thumb(t)+copy(t.title,t.artist)+
            '<span class="time">'+fmt(t.seconds)+'</span>','trackinfo')}
        ${heart(t,(queue?'q':'')+i)}</div>`).join('')
}
function quick() {
    return btn('likes','<span class="pink">'+icon('heart')+'</span>'+copy('Любимое',count(library.likes.length)))+
        quickTiles.map(([key,title,name])=>{
            const last = library.recent[key]
            return btn('quick:'+key,last?thumb(last)+copy(last.name,title):
                '<span class="thumb placeholder">'+icon(name)+'</span>'+copy(title,'Выбрать'))
        }).join('')
}
function home() {
    return `<div class="home"><section class="ym-wave-hero">
        <div class="ym-wave-bg"><canvas class="ym-wave-canvas"></canvas></div>
        <div class="ym-wave-main"><h2>Моя волна</h2>
        <div class="ym-wave-controls"></div><span class="ym-wave-footnote"></span>
        <div class="ym-wave-presets"></div></div></section><div class="quick">${quick()}</div></div>`
}
function waveControls() {
    if (page!==0) return
    const t = current()
    $('.ym-wave-controls').innerHTML = '<div class="ym-wave-controls-left">'+
        ic(t?'previous':'history','skip-back',t?'Назад':'История','ym-wave-ctrl-btn')+'</div>'+
        playButton(t?'toggle':'wave','ym-wave-play')+'<div class="ym-wave-controls-right">'+
        ic(t?'next':'new','skip-forward',t?'Далее':'Популярное в Audius','ym-wave-ctrl-btn')+'</div>'
    $('.ym-wave-footnote').textContent = pending?.wave?'Подбираем треки…':t?t.title+' — '+t.artist:'Популярное в Audius'
    $('.ym-wave-presets').innerHTML = [['wave','Моя волна'],['new','Новое'],['familiar','Знакомое']]
        .map(([key,title])=>btn(key,title,'ym-wave-chip '+(preset===key?'active':''))).join('')
}
function startSet(tracks,index=0) {
    if (!tracks.length) return toast('Нет доступных записей. Попробуйте другой запрос.')
    send('play',{tracks:tracks.slice(Math.max(0,index-99),Math.max(100,index+1)),index:Math.min(99,index)})
}
function startWave(mode) {
    preset = mode
    const familiar = [...new Map([...library.likes,...library.history].filter(t=>!hidden(t)).map(t=>[t.id,t])).values()]
    if (mode==='familiar' || (mode==='wave' && familiar.length>1)) {
        if (!familiar.length) return show(1)
        for(let i=familiar.length-1;i>0;i--) {
            const j=Math.floor(Math.random()*(i+1))
            ;[familiar[i],familiar[j]]=[familiar[j],familiar[i]]
        }
        startSet(familiar)
    } else request('new','',true)
    waveControls()
}
function searchPage() {
    return `<h1>Поиск</h1><label class="field">${icon('search')}<input type="search" enterkeyhint="search"
        placeholder="Трек или артист…" maxlength="120" value="${esc(query)}" aria-label="Поиск в Audius"></label>
        <div class="tabs inline">${Object.entries(categories).map(([k,v])=>btn('category:'+k,v)).join('')}</div>
        <div id="providers" class="inline"></div><div id="results"></div>`
}
function request(type=kind==='track'?provider:kind,id='',isWave=false) {
    clearTimeout(timer)
    pending = {kind:type,id,query,seq:++seq,wave:isWave}
    send('search',pending)
    results()
}
function searchInput() {
    query = $('input[type=search]').value
    clearTimeout(timer)
    seq++
    collection = answer = pending = null
    if (query.trim()) timer = setTimeout(()=>request(),400)
    results()
}
function results() {
    const box = $('#results')
    if (!box) return
    $('#providers').hidden = kind!=='track'
    $('#providers').innerHTML = Object.entries(providers).map(([id,name])=>
        btn('provider:'+id,name,'chip '+(provider===id?'active':''))).join('')
    const source=kind==='track'?providers[provider]:'Audius'
    $('input[type=search]').setAttribute('aria-label','Поиск в '+source)
    const heading = collection?btn('return',icon('chevron-left')+esc(collection.name),'return'):''
    if (pending) box.innerHTML = heading+'<p>Ищем в '+source+'…</p>'
    else if (!answer) box.innerHTML = '<p>'+(kind==='album'?'Введите имя артиста, чтобы открыть его альбомы.':
        'Поиск в '+source+' по названию или имени артиста.')+'</p>'
    else if (answer.error) box.innerHTML = heading+'<p>'+esc(answer.error)+'</p>'+btn('retry','Повторить','chip')
    else if (answer.suggestions) box.innerHTML = answer.suggestions.length?
        '<p>Выберите трек, чтобы найти его записи в Audius.</p>'+answer.suggestions.map((t,i)=>
            btn('lookup:'+i,thumb(t)+copy(t.title,t.artist)+icon('search'),'option')).join(''):'<p>Ничего не найдено</p>'
    else if (answer.cards) box.innerHTML = heading+(answer.cards.map((t,i)=>btn('card:'+i,thumb(t)+copy(t.name,
        answer.kind==='album'?'Альбомы артиста':answer.kind==='albums'?'Альбом':kind==='list'?'Плейлист':'Артист')+
        icon('arrow-right'),'option')).join('') || '<p>Ничего не найдено</p>')
    else box.innerHTML = heading+(answer.tracks.length?list(answer.tracks):'<p>Нет доступных записей. Попробуйте другой запрос.</p>')
}
function openCard(card,type) {
    if (type!=='album') send('remember',{kind:type==='albums'?'album':type,card})
    collection = card
    request(type==='album'?'albums':type==='artist'?'profile':'collection',card.id)
}
function libraryPage() {
    const data = library[group]
    return `<h1>Библиотека</h1><div class="tabs inline">
        ${btn('history','История')}${btn('likes','Любимое')}${btn('dislikes','Скрытые')}</div>
        ${data.length?list(data):'<div class="empty"><p>Здесь пока нет треков</p>'+btn('go:1','Найти музыку','primary')+'</div>'}`
}
function settings() {
    return `<h1>Настройки</h1><section class="panel"><h2>Воспроизведение</h2>
        <div class="inline">${phone}${copy(device,'Этот телефон · Audius')}</div>
        <p>Лайки и история хранятся на телефоне.</p></section>
        <section class="panel"><h2>Обновления</h2>
        <div class="between"><b>YouMP3 ${esc(update.version)}</b>${icon('refresh-cw')}</div>
        ${update.code?'<b>Доступна версия 0.1.'+update.code+'</b><p class="notes">'+esc(update.notes)+'</p>':''}
        <p>${esc(update.ready?'Обновление готово':update.status)}</p>
        ${update.ready?btn('install','Установить','primary'):btn('check','Проверить обновления','primary')}
        <p>Автоматическая загрузка</p>
        ${btn('network',icon('globe')+(update.mobile?'Любая сеть':'Безлимитная сеть'),'option')}</section>`
}
function show(n) {
    wave?.destroy()
    wave = null
    if (pending?.wave) { seq++; pending=null }
    if (n!==1) clearTimeout(timer)
    page=n
    select('nav', n)
    $('main').scrollTop=0
    $('main').classList.toggle('start',n===0)
    $('#actions').innerHTML = n===3?ic('go:0','x','Закрыть'):ic('go:3','settings','Настройки',update.ready?'dot':'')
    const article = $('article')
    article.innerHTML = [home,searchPage,libraryPage,settings][n]()
    if(n===0) {
        waveControls()
        wave = new WaveVisualizer($('canvas'),{isPlaying:()=>player.playing,getAudio:()=>({palette})})
    }
    if(n===1) {
        select('.tabs',Object.keys(categories).indexOf(kind),false)
        if(query.trim() && !answer && !pending && !collection) timer=setTimeout(()=>request(),400)
        const input = $('input[type=search]')
        input.oninput = searchInput
        input.onkeydown = e=>{
            if(e.key==='Enter' && query.trim()) {input.blur(); collection=null; request()}
        }
        results()
    }
    if(n===2) select('.tabs',['history','likes','dislikes'].indexOf(group),false)
    if(!matchMedia('(prefers-reduced-motion: reduce)').matches)
        article.animate([{opacity:.3,transform:'translateY(8px)'},{opacity:1,transform:'none'}],{duration:240})
}

function mini(t) {
    return btn('expand',thumb(t)+copy(t.title,player.loading?'Загрузка…':player.error?'Запись недоступна':t.artist),'trackinfo')+
        btn('devices',phone,'ic deviceKey','Где слушать')+heart(t)+playButton('toggle','filled')
}
function progress(data) {
    Object.assign(player,data)
    const duration = player.duration || (current()?.seconds || 0)*1000
    const ms = dragging?Number($('#seek')?.value || 0):player.ms
    const percent = Math.min(100,100*ms/(duration||1))+'%'
    $('#app').style.setProperty('--pos',percent)
    const seek = $('#seek')
    if(seek) {
        if(!dragging) { seek.max=duration; seek.value=ms }
        seek.style.setProperty('--value',percent)
        $('#elapsed').textContent=fmt(ms/1000)
        $('#total').textContent=fmt(duration/1000)
    }
    if($('#currentTime')) $('#currentTime').textContent=fmt(ms/1000)
}
function expanded() {
    const t = current(), big = $('#big')
    big.hidden = !full
    wave?.setEnabled(!full)
    dragging = false
    if(!full) { big.innerHTML='';return }
    big.className = textMode?'showText':''
    const top = '<div class="topline">'+ic('close','chevron-down','Свернуть')+
        btn('devices','<b>Audius</b><span>'+phone+esc(device)+'</span>','switchOutput')+
        ic('queue','list-music','Очередь')+'</div>'
    if(textMode) {
        big.innerHTML = top+'<div class="sources group">'+btn('lyrics','Текст')+btn('genius','Genius')+
            '</div><div class="reader"></div><div class="mini">'+mini(t)+'</div>'
        textTab(textMode)
        return
    }
    big.innerHTML = top+`<div class="stage"><div class="expanded-cover-frame"><div class="expanded-cover-card">
        <div class="expanded-cover-art">${cover(t,'expanded-cover')}</div></div></div></div>
        ${player.error?btn('alternatives','Запись недоступна · Найти другую','warning'):''}
        <div class="metadata"><div class="byline">${copy(t.title,player.loading?'Загрузка…':t.artist)}</div>
        ${ic('more','ellipsis','Меню трека')}</div>
        <div class="scrubber"><input id="seek" type="range" min="0" step="100" aria-label="Перемотка">
        <div class="between"><span id="elapsed"></span><span id="total"></span></div></div>
        <div class="inline transport">
        ${btn('dislike',broken,'ic '+(hidden(t)?'active':''),hidden(t)?'Вернуть в подборки':'Скрыть из подборок')}
        ${ic('previous','skip-back','Предыдущий трек','filled')}${playButton()}
        ${ic('next','skip-forward','Следующий трек','filled')}${heart(t)}</div>
        <div class="dock">${ic('repeat',player.repeat===1?'repeat-1':'repeat','Повтор',player.repeat?'active':'')}
        ${ic('lyrics','mic-2','Текст и Genius')}${ic('shuffle','shuffle','Перемешать',player.shuffle?'active':'')}</div>`
    mountCoverParallax($('.expanded-cover-frame'))
    const seek = $('#seek')
    seek.oninput=()=>{dragging=true;progress({})}
    seek.onchange=()=>{dragging=false;send('seek',{ms:Number(seek.value)})}
    seek.onpointercancel=()=>{dragging=false;progress({})}
    progress({})
}
function textTab(id) {
    textMode=id
    select('.sources',id==='lyrics'?0:1)
    $('.reader').innerHTML = '<p>Для этого трека пока нет '+(id==='lyrics'?'текста':'разбора Genius')+'.</p>'
}
function renderPlayer(old) {
    const t = current()
    $('#mini').hidden=!t
    if (t) {
        $('#mini').innerHTML=mini(t)
        if(old?.id!==t.id) {
            coverPalette(t.art).then(p=>{
                if(t.id!==current()?.id) return
                palette=p
                $('#app').style.setProperty('--cover','rgb('+p.primary.join(',')+')')
            })
        }
    } else full=false
    waveControls()
    if(!dragging) expanded()
    progress({})
    if(sheetType) sheet(sheetType)
    if(page===1) results()
    if(page===2) $$('article .row').forEach((el,i)=>el.classList.toggle('current',rows[i]?.id===t?.id))
}
function sheet(type) {
    const t=current()
    sheetType=type
    const el=$('#sheet')
    $('aside').hidden=!type
    if(!type) return
    let title,body
    if(type==='queue') {
        title='Очередь'
        body=list(player.tracks,true)
    } else if(type==='devices') {
        title='Где слушать'
        body=`<div class="currentTrack">${thumb(t)}${copy(t.title,t.artist)}<span id="currentTime">${fmt(player.ms/1000)}</span></div>
            <div class="output chosen">${phone}${copy(device,player.playing?'Сейчас играет':'Этот телефон')}${icon('check')}</div>
            <p class="caption">Сейчас доступно только это устройство</p>`
    } else {
        title='Текущая запись'
        body=btn('alternatives',icon('search')+'Найти другую запись','option')+
            btn('artistSearch',icon('circle-user-round')+'Найти артиста','option')+
            btn('queue',icon('list-music')+'Открыть очередь','option')
    }
    el.innerHTML='<div class="between"><h2>'+title+'</h2>'+ic('dismiss','x','Закрыть')+'</div>'+body
}
function goBack() {
    if(sheetType) sheet('')
    else if(full) {if(textMode) textMode=false; else full=false; expanded()}
    else if(page===1 && collection) {collection=answer=pending=null;seq++;query.trim()?request():results()}
    else if(page) show(0)
    else return false
    return true
}
window.goBack = goBack
function chooseCategory(key) {
    kind=key
    seq++
    clearTimeout(timer)
    answer=collection=pending=null
    if(page!==1) show(1)
    clearTimeout(timer)
    select('.tabs',Object.keys(categories).indexOf(kind))
    if(query.trim()) request()
    else { results(); $('input[type=search]').focus() }
}
function handle(action) {
    const [key,param]=action.split(':')
    switch(key) {
        case 'go': return show(+param)
        case 'likes': case 'history': case 'dislikes': group=key;return show(2)
        case 'provider': provider=param;return chooseCategory('track')
        case 'lookup': {
            const t=answer.suggestions[param]
            provider='track'
            query=(t.artist+' '+t.title).slice(0,120)
            $('input[type=search]').value=query
            return chooseCategory('track')
        }
        case 'category': return chooseCategory(param)
        case 'quick': {
            query=''
            chooseCategory(param)
            if(library.recent[param]) {
                $('input').blur()
                openCard(library.recent[param],param==='album'?'albums':param)
            }
            return
        }
        case 'retry': return request(answer.kind,answer.id)
        case 'card': return openCard(answer.cards[param],answer.kind)
        case 'play': return startSet(rows,+param)
        case 'select': sheet('');return send('select',{index:+param})
        case 'like': {
            const t=!param?current():param.startsWith('q')?player.tracks[+param.slice(1)]:rows[+param]
            if(!liked(t)) wave?.celebrate()
            return send('rate',{track:t,like:true})
        }
        case 'dislike':
            toast(hidden(current())?'Трек снова доступен для подборок':'Трек скрыт из подборок')
            return send('rate',{track:current(),like:false})
        case 'wave': case 'new': case 'familiar': return startWave(key)
        case 'expand': full=true;textMode=false;return expanded()
        case 'lyrics': case 'genius':
            if(textMode) return textTab(key)
            textMode=key; return expanded()
        case 'devices': case 'queue': case 'more': $('#sheet').scrollTop=0;return sheet(key)
        case 'dismiss': return sheet('')
        case 'close': case 'return': return goBack()
        case 'alternatives': case 'artistSearch':
            sheet(''); full=textMode=false; expanded()
            provider='track'
            query=key==='alternatives'?current().title:current().artist
            kind=key==='alternatives'?'track':'artist'
            show(1);return chooseCategory(kind)
        case 'install': return send('install',{code:update.code})
        case 'network': return send('network',{mobile:!update.mobile})
        default: return send(key)
    }
}
window.receive=({type,data})=>{
    if(type==='progress') return progress(data)
    if(type==='message') return toast(data)
    if(type==='device') device=data
    if(type==='library') {
        library=data
        if(page===0) $('.quick').innerHTML=quick()
        if(page===2) {
            $('article').innerHTML=libraryPage()
            select('.tabs',['history','likes','dislikes'].indexOf(group),false)
        }
        renderPlayer(current())
    }
    if(type==='player') {
        const old=player
        player=data
        if(player.error && old.error!==player.error) toast(player.error)
        renderPlayer(old.tracks[old.index])
    }
    if(type==='results' && pending && pending.seq===data.seq) {
        const search=pending
        pending=null
        if(search.wave) {
            waveControls()
            if(data.error) return toast(data.error)
            const tracks=data.tracks.filter(t=>!hidden(t) && !library.history.some(h=>h.id===t.id))
            return startSet(tracks)
        }
        answer={...search,...data}
        results()
    }
    if(type==='update') {
        update=data
        if(page===3) $('article').innerHTML=settings()
        $('#actions [data-a="go:3"]')?.classList.toggle('dot',update.ready)
        $$('nav button')[3]?.classList.toggle('dot',update.ready)
    }
}
document.addEventListener('error',e=>{
    if(e.target instanceof HTMLImageElement && !e.target.src.endsWith('/logo.svg')) e.target.src='logo.svg'
},true)
let suppressClick=0
document.addEventListener('pointerdown',e=>{
    if(e.target.closest('#mini,.expanded-cover-frame')) swipe={x:e.clientX,y:e.clientY,id:e.pointerId}
})
document.addEventListener('pointercancel',()=>swipe=null)
document.addEventListener('pointerup',e=>{
    if(!swipe || swipe.id!==e.pointerId) return
    const dx=e.clientX-swipe.x, dy=e.clientY-swipe.y
    swipe=null
    if(Math.abs(dx)>50 && Math.abs(dx)>1.5*Math.abs(dy)) {
        suppressClick=performance.now()+240
        send(dx<0?'next':'previous')
    }
})
document.addEventListener('click',e=>{
    if(performance.now()<suppressClick) return
    if(e.target===$('aside')) return sheet('')
    const button=e.target.closest('button[data-a]')
    if(button) handle(button.dataset.a)
})
window.addEventListener('resize',()=>['nav','.tabs','.sources'].forEach(q=>syncTabPill($(q))))
$('nav').innerHTML=pages.map((title,i)=>btn('go:'+i,icon(navIcons[i])+title)).join('')
show(0)
send('ready')
