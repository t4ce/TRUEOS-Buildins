use crate::javascript_dom;
use surf_quickjs::Engine;
use std::{cell::RefCell, rc::Rc};
fn fixture() -> Engine {
    let mut engine = Engine::new().unwrap();
    javascript_dom::install(
        &mut engine,
        Rc::new(RefCell::new(rp5::parse(
            "<div id=a style='width:2px;color:black'></div><div id=b></div>",
        ))),
    )
    .unwrap();
    engine
}
fn run(engine: &mut Engine, script: &str) {
    engine.eval(script.as_bytes(), "style-test", false).unwrap();
}

#[test]
fn style_locks_span_sources_and_reset_on_navigation() {
    use crate::{
        javascript::{Report, Runtime},
        scripts::Scripts,
    };
    let mut runtime = Runtime::start().unwrap();
    for (generation, width) in [(1, 10), (2, 30)] {
        let html = format!(
            "<p>styled</p><script>document.querySelector('p').style.width='{width}px'</script><script>document.querySelector('p').style.width='99px';if(document.querySelector('p').style.width!=='99px')throw Error('later same-field write was ignored')</script>"
        );
        let doc = rp5::parse(&html);
        let mut scripts = Scripts::default();
        scripts.extract(&doc, "https://fixture.test/style");
        runtime.begin_page(
            generation,
            "https://fixture.test/style",
            scripts.sources,
            doc,
        );
        let mut frozen = None;
        let waiting = std::time::Instant::now();
        while waiting.elapsed() < std::time::Duration::from_secs(3) {
            std::thread::yield_now();
            for report in runtime.poll() {
                match report {
                    Report::Evaluated { result, .. } => assert!(result.is_ok(), "{result:?}"),
                    Report::JobError { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
            if let Some(doc) = runtime.take_initial_document(generation) {
                frozen = Some(doc);
                break;
            }
        }
        let doc = frozen.expect("snapshot");
        let node = doc
            .nodes
            .iter()
            .enumerate()
            .find(|(id, _)| doc.name(*id) == "p")
            .unwrap()
            .0;
        assert!(
            doc.element(node)
                .unwrap()
                .2
                .iter()
                .any(|a| a.name == "style" && a.value.contains("99px"))
        );
    }
}

#[test]
fn inline_style_tracks_last_valid_field_write_and_keeps_identity() {
    let mut engine = fixture();
    run(
        &mut engine,
        r#"
    const a=document.getElementById('a'),s=a.style;
    if(!(s instanceof CSSStyleDeclaration)||s!==a.style||s.width!=='2px'||s.parentRule!==null||!('width' in s)||('noSuchStyleField' in s))throw Error('declaration reads');
    s.width='invalid';s.width='20px';s.width='30px';if(s.width!=='30px')throw Error('last valid write');
    s.backgroundColor='red';s['background-color']='blue';if(s.backgroundColor!=='#00f')throw Error('alias');
    s.setProperty('overflow','hidden','important');s.setProperty('overflow','scroll');if(s.overflow!=='scroll'||s.getPropertyPriority('overflow')!=='')throw Error('priority');
    document.getElementById('b').style.width='40px';if(document.getElementById('b').style.width!=='40px')throw Error('element scope');
    if(!a.getAttribute('style').includes('30px')||s.item(999)!==''||s[0]!==s.item(0)||[...s].length!==s.length)throw Error('rp5 reflection');
 "#,
    );
}
#[test]
fn css_text_attribute_and_jquery_writes_keep_normal_last_write_semantics() {
    let mut engine = fixture();
    run(
        &mut engine,
        r#"
    const a=document.getElementById('a');a.style.width='10px';
    a.style.cssText='width:30px;height:40px';if(a.style.width!=='30px'||a.style.height!=='40px')throw Error('cssText replacement');
    a.setAttribute('style','width:80px;height:90px;overflow:hidden');
    if(a.style.width!=='80px'||a.style.height!=='90px'||a.style.overflow!=='hidden')throw Error('attribute replacement');
    $(a).attr('style','width:99px;display:block');if(a.style.width!=='99px'||a.style.display!=='block')throw Error('jquery replacement');
    a.removeAttribute('style');if(a.style.width!=='')throw Error('attribute removal');
    const b=document.getElementById('b');b.setAttribute('style','width:7px');b.setAttribute('style','width:9px');b.style.width='11px';if(b.style.width!=='11px')throw Error('attribute updates');
 "#,
    );
}
#[test]
fn shorthand_and_custom_properties_share_canonical_field_accounting() {
    let mut engine = fixture();
    run(
        &mut engine,
        r#"
    const s=document.getElementById('a').style;
    s.margin='1px 2px';s.marginTop='10px';s.setProperty('margin-left','11px');if(s.marginTop!=='10px'||s.marginLeft!=='11px')throw Error('shorthand updates');
    s.setProperty('--Tone','red');s.setProperty('--Tone','blue');s.setProperty('--tone','green');
    if(s.getPropertyValue('--Tone')!=='blue'||s.getPropertyValue('--tone')!=='green')throw Error('custom property case');
    if(s.removeProperty('--Tone')!=='blue'||s.getPropertyValue('--Tone')!=='')throw Error('custom property removal');
    const b=document.getElementById('b').style;b.paddingLeft='3px';b.padding='10px';if(b.paddingLeft!=='10px')throw Error('shorthand update');
 "#,
    );
}
#[test]
fn rejected_values_and_mutation_quota_do_not_latch_uncommitted_fields() {
    let mut engine = fixture();
    run(
        &mut engine,
        r#"
    const s=document.getElementById('a').style;
    s.setProperty('height','10px','bad');s.height='12px';if(s.height!=='12px')throw Error('invalid priority latched');
    s.width='10px; height:100px';s.width='17px';if(s.width!=='17px'||s.height!=='12px')throw Error('declaration injection');
    let failed=false;try{s.setProperty('--large','x'.repeat(300000))}catch(e){failed=e.name==='QuotaExceededError'}if(!failed)throw Error('quota');
    s.setProperty('--large','small');if(s.getPropertyValue('--large')!=='small')throw Error('failed mutation latched');
 "#,
    );
}
