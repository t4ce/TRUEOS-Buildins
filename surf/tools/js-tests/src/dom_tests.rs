use crate::javascript_dom::{self, SharedDocument};
use surf_quickjs::Engine;
use std::{cell::RefCell, rc::Rc};

fn fixture(html: &str) -> (Engine, SharedDocument) {
    let document = Rc::new(RefCell::new(rp5::parse(html)));
    let mut engine = Engine::new().unwrap();
    javascript_dom::install(&mut engine, document.clone()).unwrap();
    (engine, document)
}
fn evaluate(engine: &mut Engine, source: &str) {
    engine
        .eval(source.as_bytes(), "dom-fixture.js", false)
        .unwrap();
}

#[test]
fn local_storage_shim_shares_prefixed_box_without_cookie_collisions() {
    let (mut engine, _) = fixture("<p>store</p>");
    evaluate(
        &mut engine,
        r#"
        if(!(localStorage instanceof Storage)||localStorage.length!==0||localStorage.getItem('missing')!==null||localStorage.missing!==undefined)throw Error('empty storage');
        document.cookie='theme=cookie';localStorage.setItem('theme','local');
        if(document.cookie!=='theme=cookie'||localStorage.getItem('theme')!=='local')throw Error('namespace collision');
        localStorage.count=42;localStorage.setItem('empty','');
        if(localStorage.count!=='42'||localStorage.getItem('empty')!==''||localStorage.length!==3||localStorage.key(0)!=='theme'||localStorage.key(99)!==null)throw Error('storage reads');
        if(Object.keys(localStorage).join(',')!=='theme,count,empty'||!('theme' in localStorage)||('missing' in localStorage))throw Error('named properties');
        delete localStorage.count;localStorage.removeItem('absent');
        Object.defineProperty(localStorage,'defined',{value:'yes',configurable:true});
        if(localStorage.defined!=='yes')throw Error('defineProperty');
        localStorage.setItem('setItem','reserved');if(typeof localStorage.setItem!=='function'||localStorage.getItem('setItem')!=='reserved')throw Error('method collision');
        localStorage.clear();if(localStorage.length!==0||document.cookie!=='theme=cookie')throw Error('clear namespaces');
        let failed=false;try{Storage.prototype.getItem.call({},'a')}catch(e){failed=e instanceof TypeError}if(!failed)throw Error('brand');
        failed=false;try{localStorage.setItem('a')}catch(e){failed=e instanceof TypeError}if(!failed)throw Error('required args');
    "#,
    );
    let (mut fresh, _) = fixture("<p>fresh</p>");
    evaluate(
        &mut fresh,
        "if(localStorage.length!==0||document.cookie!=='')throw Error('previous box restored')",
    );
}

#[test]
fn session_storage_is_a_read_only_prefixed_view_of_the_same_box() {
    let (mut engine,_)=fixture("<p>storage</p>");
    evaluate(&mut engine,r#"
        document.cookie='theme=cookie';localStorage.setItem('theme','local');
        if(!(sessionStorage instanceof Storage)||sessionStorage===localStorage||sessionStorage!==globalThis.sessionStorage)throw Error('view');
        if(sessionStorage.getItem('theme')!==null||sessionStorage.theme!==undefined||sessionStorage.length!==0||sessionStorage.key(0)!==null)throw Error('prefix isolation');
        sessionStorage.setItem('theme','session');sessionStorage.theme='assigned';
        Object.defineProperty(sessionStorage,'defined',{value:'ignored',configurable:true});
        delete sessionStorage.theme;sessionStorage.removeItem('theme');sessionStorage.clear();
        sessionStorage.setItem('big','x'.repeat(1100000));
        localStorage.setItem('after','works');document.cookie='after=works';
        if(sessionStorage.length!==0||sessionStorage.getItem('theme')!==null||Object.keys(sessionStorage).length)throw Error('session write admitted');
        if(localStorage.getItem('theme')!=='local'||localStorage.getItem('after')!=='works'||document.cookie!=='theme=cookie; after=works')throw Error('shared storage changed or exhausted');
    "#);
}

#[test]
fn cookie_and_storage_writes_use_one_cumulative_quota() {
    let (mut engine, _) = fixture("<p>store</p>");
    evaluate(
        &mut engine,
        r#"
        document.cookie='keep=yes';
        localStorage.setItem('large','x'.repeat(600000));
    "#,
    );
    evaluate(
        &mut engine,
        r#"
        document.cookie='large='+'x'.repeat(500000);
        document.cookie='keep=changed';
        if(document.cookie!=='keep=yes'||localStorage.getItem('large').length!==600000)throw Error('shared quota');
        let failed=false;try{localStorage.setItem('after','no')}catch(e){failed=e.name==='QuotaExceededError'}if(!failed)throw Error('storage quota');
        localStorage.clear();if(localStorage.length!==0)throw Error('clear');
        failed=false;try{localStorage.setItem('after','no')}catch(e){failed=e.name==='QuotaExceededError'}if(!failed)throw Error('cumulative budget renewed');
    "#,
    );
}

#[test]
fn selectors_create_lazy_identity_preserving_standard_wrappers() {
    let (mut engine, _) =
        fixture("<main id='box'><p class='note'>one</p><p class='note'>two</p></main>");
    evaluate(
        &mut engine,
        r#"
        const main=document.getElementById('box');
        if(document.currentScript!==null)throw Error('currentScript outside script execution');
        if(main!==document.querySelector('main#box'))throw Error('identity');
        if(!(main instanceof Element)||!(main instanceof Node)||!(document instanceof Document))throw Error('interfaces');
        const notes=main.querySelectorAll(':scope > p.note');
        if(!(notes instanceof NodeList)||notes.length!==2||notes.item(0)!==notes[0]||notes.item(2)!==null||notes[2]!==undefined)throw Error('NodeList');
        if([...notes].map(node=>node.textContent).join(',')!=='one,two')throw Error('order');
        notes.forEach((node,index,list)=>{if(list!==notes||list[index]!==node)throw Error('foreach');});
        if(main.querySelector('main')!==null||main.querySelector('p')!==notes[0])throw Error('element descendants');
        if(document.querySelector(':scope')!==document.documentElement)throw Error('document scope');
        if(document.getElementById('missing')!==null||document.getElementById('')!==null)throw Error('missing');
        if(main.tagName!=='MAIN'||main.nodeName!=='MAIN'||main.localName!=='main'||main.nodeType!==Node.ELEMENT_NODE)throw Error('names');
        if(main.ownerDocument!==document||document.ownerDocument!==null||!main.isConnected)throw Error('document relation');
        Array.prototype.toJSON=()=>{throw Error('inherited transport hook')};
        if(document.getElementById('box')!==main)throw Error('transport corrupted');
        delete Array.prototype.toJSON;
        if(document.head.tagName!=='HEAD'||document.body.tagName!=='BODY'||document.documentElement.tagName!=='HTML')throw Error('document roots');
        if(typeof __surfDom!=='undefined'||typeof fetch!=='undefined'||typeof window!=='undefined'||typeof document.createElement!=='function')throw Error('unexpected host API');
    "#,
    );
}

#[test]
fn class_list_and_namespaced_elements_cover_monaco_style_dom_basics() {
    let (mut engine, _) = fixture("<p>compat</p>");
    evaluate(
        &mut engine,
        r#"
        const element = document.createElement('div');
        element.setAttribute('class', 'alpha beta alpha');
        const list = element.classList;
        if (list !== element.classList || !(list instanceof DOMTokenList)) throw Error('identity');
        if (list.length !== 2 || list[0] !== 'alpha' || list.item(1) !== 'beta' || list.item(2) !== null) throw Error('tokens');
        if (list.value !== 'alpha beta alpha') throw Error('raw value');
        list.add('gamma', 'beta');
        if (element.className !== 'alpha beta gamma') throw Error('add');
        if (list.toggle('beta') !== false || list.toggle('beta') !== true) throw Error('toggle');
        if (!list.replace('gamma', 'delta') || list.replace('missing', 'x')) throw Error('replace');
        list.value = 'one two';
        if ([...list].join('.') !== 'one.two' || list.contains('two') !== true) throw Error('value set');
        let invalid = false; try { list.add(''); } catch (error) { invalid = error.name === 'SyntaxError'; }
        if (!invalid) throw Error('empty token');
        invalid = false; try { list.add('a b'); } catch (error) { invalid = error.name === 'InvalidCharacterError'; }
        if (!invalid) throw Error('space token');
        const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
        if (svg.namespaceURI !== 'http://www.w3.org/2000/svg' || svg.localName !== 'svg') throw Error('svg');
        svg.classList.add('icon');
        if (svg.getAttribute('class') !== 'icon') throw Error('svg classList');
        const rect = document.createElementNS('http://www.w3.org/2000/svg', 'rect');
        svg.appendChild(rect);
        document.body.appendChild(svg);
        if (rect.parentNode !== svg || rect.namespaceURI !== svg.namespaceURI) throw Error('svg tree');
        let namespace = false; try { document.createElementNS('urn:other', 'x'); } catch (error) { namespace = error.name === 'NotSupportedError'; }
        if (!namespace) throw Error('unknown namespace');
        const textarea = document.createElement('textarea');
        textarea.hidden = true;
        if (!textarea.hidden || !textarea.hasAttribute('hidden') || textarea.getAttribute('hidden') !== '') throw Error('hidden true reflection');
        textarea.hidden = false;
        if (textarea.hidden || textarea.hasAttribute('hidden')) throw Error('hidden false reflection');
        const button = document.createElement('button');
        button.disabled = true;
        if (!button.disabled || !button.hasAttribute('disabled')) throw Error('disabled reflection');
        button.readOnly = true;
        if (!button.readOnly || !button.hasAttribute('readonly')) throw Error('readOnly reflection');
        const parent = document.createElement('div'), first = document.createElement('span'), text = document.createTextNode('x'), second = document.createElement('b');
        parent.append(first, text, second);
        if (parent.children !== parent.children || parent.children.length !== 2 || parent.children[0] !== first || parent.children[1] !== second || parent.childElementCount !== 2) throw Error('element children');
        if (parent.firstElementChild !== first || parent.lastElementChild !== second || first.nextElementSibling !== second || second.previousElementSibling !== first) throw Error('element sibling navigation');
        parent.appendChild(document.createElement('i'));
        if (parent.children.length !== 3) throw Error('live element children');
        "#,
    );
}

#[test]
fn mutation_observer_delivers_attribute_and_child_records_in_microtasks() {
    let (mut engine, _) = fixture("<p>observer</p>");
    evaluate(
        &mut engine,
        r#"
        globalThis.records = [];
        const root = document.createElement('div');
        document.body.appendChild(root);
        const observer = new MutationObserver(list => records.push(...list));
        observer.observe(root, {attributes:true, attributeOldValue:true, attributeFilter:['class','id'], childList:true, subtree:true});
        root.setAttribute('class', 'one');
        root.className = 'two';
        root.id = 'root';
        root.setAttribute('data-ignored', 'yes');
        const child = document.createElement('span');
        root.appendChild(child);
        child.className = 'kid';
        globalThis.root = root;
        globalThis.child = child;
        globalThis.observer = observer;
        "#,
    );
    while engine.execute_pending_job().unwrap() {}
    evaluate(
        &mut engine,
        r#"
        const attributes = records.filter(record => record.type === 'attributes');
        if (attributes.map(record => record.attributeName).join(',') !== 'class,class,id,class') throw Error('attribute order');
        if (attributes[0].oldValue !== null || attributes[1].oldValue !== 'one' || attributes[2].oldValue !== null || attributes[3].oldValue !== null) throw Error('old values');
        if (records.some(record => record.attributeName === 'data-ignored')) throw Error('filter');
        if (!records.some(record => record.type === 'childList' && record.target === root && record.addedNodes[0] === child)) throw Error('child list');
        observer.disconnect();
        const count = records.length;
        root.className = 'after';
        if (records.length !== count) throw Error('disconnect');
        "#,
    );
}

#[test]
fn boilerplate_helpers_cover_monaco_event_tree_css_escape_and_canvas_probes() {
    let (mut engine, _) = fixture("<p>helpers</p>");
    evaluate(
        &mut engine,
        r#"
        const parent = document.createElement('div');
        const one = document.createElement('span'), two = document.createElement('span');
        parent.append(one, 'text', two);
        if (parent.childNodes.length !== 3 || parent.firstChild !== one || parent.lastChild !== two) throw Error('append');
        parent.prepend('first');
        if (parent.firstChild.textContent !== 'first' || !parent.contains(one) || !parent.hasChildNodes()) throw Error('prepend contains');
        const replacement = document.createElement('b');
        if (parent.replaceChild(replacement, one) !== one || parent.contains(one) || replacement.parentNode !== parent) throw Error('replaceChild');
        replacement.before('before'); replacement.after('after');
        if (replacement.previousSibling.textContent !== 'before' || replacement.nextSibling.textContent !== 'after') throw Error('before after');
        replacement.remove();
        if (replacement.parentNode !== null) throw Error('remove');
        parent.replaceChildren('only');
        if (parent.firstChild.textContent !== 'only' || parent.childNodes.length !== 1) throw Error('replaceChildren');
        parent.insertAdjacentHTML('beforeend', '<i>tail</i>');
        if (parent.lastChild.tagName !== 'I' || parent.lastChild.textContent !== 'tail') throw Error('insertAdjacentHTML');
        if (CSS.escape('a b') !== 'a\\ b' || CSS.escape('1abc') !== '\\31 abc' || CSS.escape('-') !== '\\-') throw Error('CSS.escape');
        const pointer = new PointerEvent('pointerdown', {clientX:12, pointerId:7, pointerType:'mouse'});
        if (!(pointer instanceof MouseEvent) || !(pointer instanceof UIEvent) || pointer.clientX !== 12 || pointer.pointerId !== 7 || pointer.pointerType !== 'mouse') throw Error('pointer event');
        const keyboard = new KeyboardEvent('keydown', {key:'a', ctrlKey:true});
        if (keyboard.key !== 'a' || !keyboard.ctrlKey || !keyboard.getModifierState('Control')) throw Error('keyboard event');
        if (document.queryCommandSupported('copy') || document.execCommand('copy')) throw Error('clipboard admission');
        const canvas = document.createElement('canvas');
        const context = canvas.getContext('2d');
        if (!context || context !== canvas.getContext('2d') || context.canvas !== canvas) throw Error('canvas context');
        context.font='11px monospace';
        if (Math.abs(context.measureText('hello').width - 30) > 0.001 || canvas.getContext('webgl') !== null || parent.getContext('2d') !== null) throw Error('canvas probe');
    "#,
    );
}

#[test]
fn attributes_reflect_into_rp5_and_dom_string_conversion_is_standard() {
    let (mut engine, document) = fixture("<div id='before' class='old' title='x'></div>");
    evaluate(
        &mut engine,
        r#"
        const node=document.getElementById('before');
        node.id='after';node.className='new';node.setAttribute('DATA-COUNT',123);
        node.setAttribute('style','background-color:red');node.removeAttribute('title');
        if(document.getElementById('before')!==null||document.getElementById('after')!==node||document.querySelector('.new[data-count="123"]')!==node)throw Error('reflection');
        if(node.id!=='after'||node.className!=='new'||node.getAttribute('data-count')!=='123'||node.getAttribute('title')!==null||node.hasAttribute('title'))throw Error('attributes');
        node.setAttribute('nullable',null);if(node.getAttribute('nullable')!=='null')throw Error('null DOMString');
        node.setAttribute('1@','valid');if(node.getAttribute('1@')!=='valid')throw Error('current DOM attribute name rules');
    "#,
    );
    let doc = document.borrow();
    let id = doc
        .nodes
        .iter()
        .enumerate()
        .find_map(|(id, _)| (doc.name(id) == "div").then_some(id))
        .unwrap();
    let (_, _, attrs) = doc.element(id).unwrap();
    assert!(
        attrs
            .iter()
            .any(|a| a.name == "style" && a.value == "background-color:red")
    );
    assert!(attrs.iter().any(|a| a.name == "id" && a.value == "after"));
}

#[test]
fn text_content_replaces_children_but_old_wrappers_and_static_lists_remain_valid() {
    let (mut engine, document) = fixture("<div id='box'>before<!-- comment --><b>bold</b></div>");
    evaluate(
        &mut engine,
        r#"
        const box=document.getElementById('box'),oldText=box.firstChild,comment=oldText.nextSibling;
        const old=document.querySelectorAll('b'),bold=old[0];
        if(box.textContent!=='beforebold'||comment.textContent!==' comment '||oldText.nodeValue!=='before')throw Error('text reads');
        box.textContent='after';
        if(box.textContent!=='after'||box.firstChild.textContent!=='after'||box.firstChild===oldText)throw Error('replacement');
        if(bold.parentNode!==null||bold.isConnected||bold.ownerDocument!==document||old.length!==1||old[0]!==bold||document.querySelector('b')!==null)throw Error('detached nodes');
        bold.textContent='detached';if(bold.textContent!=='detached'||box.textContent!=='after')throw Error('detached mutation');
        box.textContent=null;if(box.firstChild!==null||box.textContent!=='')throw Error('nullable text');
        box.textContent='again';box.textContent=undefined;if(box.textContent!=='')throw Error('undefined nullable text');
        oldText.nodeValue=undefined;if(oldText.nodeValue!=='')throw Error('undefined nullable nodeValue');
        document.textContent='ignored';if(document.textContent!==null||document.body===null)throw Error('Document setter');
        box.nodeValue='ignored';if(box.nodeValue!==null)throw Error('element nodeValue');
    "#,
    );
    assert!(
        !document
            .borrow()
            .text_content(document.borrow().root)
            .contains("after")
    );
}

#[test]
fn invalid_names_selectors_arguments_and_unimplemented_selectors_fail_explicitly() {
    let (mut engine, _) = fixture("<div id='box'></div><svg class='icon'></svg>");
    evaluate(
        &mut engine,
        r#"
        const box=document.getElementById('box');
        for(const name of ['', 'a b','a/b','a=b','a>b','a\0b']) {
            let failed=false;try{box.setAttribute(name,'x')}catch(error){failed=error instanceof DOMException&&error.name==='InvalidCharacterError'&&error.code===5}
            if(!failed)throw Error('invalid name accepted: '+name);
        }
        let failed=false;try{document.querySelector('[')}catch(error){failed=error instanceof DOMException&&error.name==='SyntaxError'&&error.code===12}
        if(!failed)throw Error('invalid selector accepted');
        failed=false;try{document.querySelector('div:has(p)')}catch(error){failed=error.name==='NotSupportedError'}
        if(!failed)throw Error('unsupported selector silently accepted');
        for(const call of [()=>box.setAttribute('a'),()=>box.getAttribute(),()=>document.querySelector(),()=>document.getElementById(),()=>box.id=Symbol('x'),()=>new Element(),()=>new NodeList()]) {
            failed=false;try{call()}catch(error){failed=error instanceof TypeError}if(!failed)throw Error('missing TypeError');
        }
        failed=false;try{box.textContent='\ud800'}catch(error){failed=error.name==='NotSupportedError'}
        if(!failed)throw Error('unrepresentable DOMString was silently changed');
        failed=false;try{document.querySelector('svg').className}catch(error){failed=error.name==='NotSupportedError'}
        if(!failed)throw Error('SVGAnimatedString was approximated');
    "#,
    );
}

#[test]
fn mutation_limits_reject_writes_before_changing_the_document() {
    let (mut engine, _) = fixture("<div id='box'>before</div>");
    evaluate(
        &mut engine,
        r#"
        const box=document.getElementById('box');
        let failed=false;try{box.textContent='x'.repeat(256*1024+1)}catch(error){failed=error.name==='QuotaExceededError'}
        if(!failed||box.textContent!=='before')throw Error('non-atomic quota rejection');
        box.textContent='small';if(box.textContent!=='small')throw Error('quota poisoned later work');
    "#,
    );
}

#[test]
fn cookies_are_navigation_local_pairs_with_setter_conversion() {
    let (mut engine, _) = fixture("<p>cookies</p>");
    evaluate(
        &mut engine,
        r#"
        if(document.cookie!=='')throw Error('initial jar');
        document.cookie={toString(){return 'a=one; Path=/; Secure'}};
        document.cookie='b=two'; document.cookie='a=new';
        if(document.cookie!=='a=new; b=two')throw Error(document.cookie);
        document.cookie='a=; Max-Age=-1';
        if(document.cookie!=='b=two')throw Error('delete');
    "#,
    );
    let (mut fresh, _) = fixture("<p>fresh</p>");
    evaluate(
        &mut fresh,
        "if(document.cookie!=='')throw Error('persisted cookies')",
    );
}

#[test]
fn oversized_cookie_write_is_silently_ignored_and_latches() {
    let (mut engine, _) = fixture("<p>cookies</p>");
    evaluate(
        &mut engine,
        r#"
        document.cookie='keep=yes';
        document.cookie='big='+String.fromCharCode(1).repeat(200000);
        document.cookie='keep=changed';
        if(document.cookie!=='keep=yes')throw Error('oversized setter did not latch');
    "#,
    );
}

#[test]
fn select_options_and_element_scroll_methods_work() {
    let (mut engine, _) = fixture(
        r#"<select id="lang"><option value="rust">Rust</option><option value="ts" selected>TypeScript</option></select><div id="box"></div>"#,
    );
    evaluate(
        &mut engine,
        r#"
        const sel = document.getElementById('lang');
        if (sel.selectedIndex !== 1 || sel.value !== 'ts' || sel.options.length !== 2) throw Error('select init');
        sel.selectedIndex = 0;
        if (sel.value !== 'rust' || sel.options.selectedIndex !== 0) throw Error('select set');
        const box = document.getElementById('box');
        box.scrollTo({ left: 10, top: 20 });
        if (box.scrollLeft !== 10 || box.scrollTop !== 20) throw Error('scrollTo:' + box.scrollLeft + ',' + box.scrollTop);
        box.scrollBy(5, 15);
        if (box.scrollLeft !== 15 || box.scrollTop !== 35) throw Error('scrollBy:' + box.scrollLeft + ',' + box.scrollTop);
        box.scrollIntoView({ block: 'nearest' });
    "#,
    );
}

#[test]
fn spec_canvas2d_surf_supports_state_transforms_paths_and_exports() {
    let (mut engine, _) = fixture(r#"<canvas id="c"></canvas>"#);
    evaluate(
        &mut engine,
        r#"
        const c = document.getElementById('c');
        if (c.width !== 300 || c.height !== 150) throw Error('default size');
        c.width = 640; c.height = 320;
        if (c.width !== 640 || c.height !== 320) throw Error('updated size');
        const ctx = c.getContext('2d');
        if (!(ctx instanceof CanvasRenderingContext2D) || ctx.canvas !== c) throw Error('ctx identity');
        ctx.save();
        ctx.translate(10, 20);
        ctx.scale(2, 3);
        const m = ctx.getTransform();
        if (!(m instanceof DOMMatrix) || m.a !== 2 || m.d !== 3 || m.e !== 10 || m.f !== 20) throw Error('transform');
        ctx.setLineDash([4, 2, 1]);
        if (ctx.getLineDash().length !== 6) throw Error('lineDash');
        ctx.restore();
        if (!ctx.getTransform().isIdentity || ctx.getLineDash().length !== 0) throw Error('restore');
        const path = new Path2D();
        path.roundRect(0, 0, 10, 10, 2);
        ctx.fill(path);
        const grad = ctx.createConicGradient(0, 10, 10);
        grad.addColorStop(0, '#fff');
        const pat = ctx.createPattern(c, 'repeat');
        pat.setTransform(new DOMMatrix());
        const tm = ctx.measureText('hello');
        if (!(tm instanceof TextMetrics) || tm.width <= 0) throw Error('TextMetrics');
        const img = ctx.createImageData(4, 4);
        if (!(img instanceof ImageData) || img.data.length !== 64) throw Error('ImageData');
        if (!c.toDataURL().startsWith('data:image/png;base64,')) throw Error('toDataURL');
    "#,
    );
}
