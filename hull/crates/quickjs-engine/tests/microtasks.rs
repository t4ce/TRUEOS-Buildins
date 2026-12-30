use hull_quickjs::Engine;

fn eval(engine: &mut Engine, source: &str) {
    engine
        .eval(source.as_bytes(), "microtasks.js", false)
        .unwrap();
}

#[test]
fn queue_microtask_shares_fifo_with_promise_jobs_and_runs_after_script() {
    let mut engine = Engine::new().unwrap();
    eval(
        &mut engine,
        r#"
        'use strict';
        globalThis.order = [];
        globalThis.received = null;
        globalThis.afterThrow = false;
        queueMicrotask(function (value) {
            received = { self: this, argc: arguments.length, value };
            order.push('a');
            queueMicrotask(() => order.push('d'));
        });
        Promise.resolve().then(() => order.push('b'));
        queueMicrotask(() => order.push('c'));
        queueMicrotask(() => { throw Error('microtask boom'); });
        queueMicrotask(() => { afterThrow = true; order.push('e'); });
        if (order.length !== 0) throw Error('microtask ran synchronously');
        "#,
    );
    let mut errors = Vec::new();
    while engine.has_pending_jobs() {
        match engine.execute_pending_job() {
            Ok(true) => {}
            Ok(false) => break,
            Err(error) => errors.push(error),
        }
    }
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("microtask boom"), "{errors:?}");
    eval(
        &mut engine,
        r#"
        if (order.join(',') !== 'a,b,c,e,d') throw Error(`bad order: ${order}`);
        if (!afterThrow) throw Error('throw skipped later microtasks');
        if (received.self !== undefined || received.argc !== 0 || received.value !== undefined)
            throw Error('microtask call context');
        "#,
    );
}

#[test]
fn queue_microtask_rejects_non_callables_and_reports_spec_arity() {
    let mut engine = Engine::new().unwrap();
    eval(
        &mut engine,
        r#"
        if (queueMicrotask.length !== 1) throw Error('arity');
        for (const value of [undefined, null, 1, 'x', {}, []]) {
            let thrown;
            try { queueMicrotask(value); } catch (error) { thrown = error; }
            if (!(thrown instanceof TypeError)) throw Error('expected TypeError');
        }
        "#,
    );
}

#[test]
fn microtask_box_is_bounded_and_accepts_again_after_a_drain() {
    let mut engine = Engine::new().unwrap();
    eval(
        &mut engine,
        r#"
        globalThis.count = 0;
        for (let index = 0; index < 256; index++) queueMicrotask(() => count++);
        let overflow;
        try { queueMicrotask(() => count++); } catch (error) { overflow = error; }
        if (!overflow || overflow.name !== 'QuotaExceededError')
            throw Error(`wrong overflow: ${overflow}`);
        "#,
    );
    assert!(engine.execute_pending_job().unwrap());
    eval(
        &mut engine,
        r#"
        if (count !== 1) throw Error('queued job did not run');
        queueMicrotask(() => count++);
        "#,
    );
    while engine.execute_pending_job().unwrap() {}
    eval(
        &mut engine,
        r#"
        if (count !== 257) throw Error(`count ${count}`);
        "#,
    );
}
