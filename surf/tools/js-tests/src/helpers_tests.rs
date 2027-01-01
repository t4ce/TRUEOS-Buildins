use surf_quickjs::Engine;

fn verify(source: &str) {
    let mut engine = Engine::new().unwrap();
    crate::javascript_dom::base64_codec::install(&mut engine).unwrap();
    engine
        .eval(
            include_bytes!("../../../src/javascript_helpers.js"),
            "surf:helpers",
            false,
        )
        .unwrap();
    engine
        .eval(source.as_bytes(), "helpers-test.js", false)
        .unwrap();
}

#[test]
fn base64_matches_known_vectors_and_round_trips_every_byte() {
    verify(
        r#"
        for (const [text, encoded] of [['',''], ['f','Zg=='], ['fo','Zm8='], ['foo','Zm9v'],
                ['foob','Zm9vYg=='], ['fooba','Zm9vYmE='], ['foobar','Zm9vYmFy'], ['\0\xff','AP8=']]) {
            if (btoa(text) !== encoded || atob(encoded) !== text) throw Error('known vector failed');
        }
        let bytes = '';
        for (let byte = 0; byte < 256; byte++) bytes += String.fromCharCode(byte);
        if (atob(btoa(bytes)) !== bytes) throw Error('all-byte round trip failed');
    "#,
    );
}

#[test]
fn base64_decoder_accepts_ascii_whitespace_and_optional_padding() {
    verify(
        r#"
        for (const encoded of ['Zg', 'Zg==', 'Z h = =\t\n\f\r ', 'Zh']) {
            if (atob(encoded) !== 'f') throw Error('forgiving single-byte decode failed');
        }
        for (const encoded of ['Zm8', 'Zm8=', 'Zm9']) {
            if (atob(encoded) !== 'fo') throw Error('forgiving double-byte decode failed');
        }
        if (atob('\t\n\f\r ') !== '') throw Error('whitespace-only input failed');
    "#,
    );
}

#[test]
fn base64_rejects_bad_padding_alphabet_lengths_and_non_byte_strings() {
    verify(
        r#"
        for (const encoded of ['A', 'AAAAA', '=', '==', '===', '====', 'Zg=', 'Zg===',
                'Zm8==', 'Z=g=', 'Zg==A', 'Zg==\v', 'Zg==\u00a0', 'Zm_8', 'Zm-8', '😀']) {
            let rejected = false;
            try { atob(encoded); } catch (error) { rejected = error.name === 'InvalidCharacterError'; }
            if (!rejected) throw Error('invalid Base64 accepted: ' + encoded);
        }
        for (const text of ['\u0100', '\ud800', '\udc00', '😀', 'ab\u0100', 'abc\u0100']) {
            let rejected = false;
            try { btoa(text); } catch (error) { rejected = error.name === 'InvalidCharacterError'; }
            if (!rejected) throw Error('non-byte string accepted');
        }
    "#,
    );
}

#[test]
fn base64_uses_string_coercion_and_requires_an_argument() {
    verify(
        r#"
        if (btoa(null) !== 'bnVsbA==' || btoa(undefined) !== 'dW5kZWZpbmVk' || btoa(123) !== 'MTIz')
            throw Error('primitive coercion failed');
        if (btoa({toString() { return 'f'; }}) !== 'Zg==' || atob({toString() { return 'Zg'; }}) !== 'f')
            throw Error('object coercion failed');
        for (const call of [() => atob(), () => btoa(), () => atob(Symbol()), () => btoa(Symbol())]) {
            let rejected = false;
            try { call(); } catch (error) { rejected = error instanceof TypeError; }
            if (!rejected) throw Error('missing argument or Symbol accepted');
        }
        if (typeof document !== 'undefined' || typeof DOMException !== 'undefined')
            throw Error('helpers introduced browser objects');
    "#,
    );
}

#[test]
fn text_decoder_handles_utf8_and_utf16_with_bom_and_fatal_modes() {
    verify(
        r#"
        const utf8 = new TextDecoder();
        if (utf8.decode(new Uint8Array([0xef,0xbb,0xbf,0x66,0x6f,0x6f])) !== 'foo') throw Error('utf8 bom');
        if (new TextDecoder('utf-8', {ignoreBOM:true}).decode(new Uint8Array([0xef,0xbb,0xbf,0x66])) !== '\ufefff') throw Error('utf8 bom kept');
        if (utf8.decode(new Uint8Array([0xf0,0x9f,0x98,0x80])) !== '😀') throw Error('utf8 scalar');
        if (utf8.decode(new Uint8Array([0xc0,0xaf])).length !== 2) throw Error('utf8 replacement');
        let fatal = false; try { new TextDecoder('utf-8', {fatal:true}).decode(new Uint8Array([0xff])); } catch (error) { fatal = error instanceof TypeError; }
        if (!fatal) throw Error('utf8 fatal');
        const le = new TextDecoder('UTF-16LE'), be = new TextDecoder('utf-16be');
        if (le.decode(new Uint8Array([0xff,0xfe,0x66,0,0x6f,0])) !== 'fo') throw Error('utf16le');
        if (be.decode(new Uint8Array([0xfe,0xff,0,0x66,0,0x6f])) !== 'fo') throw Error('utf16be');
        let unsupported = false; try { new TextDecoder('x-unknown'); } catch (error) { unsupported = error instanceof RangeError; }
        if (!unsupported) throw Error('unsupported encoding');
        let invalid = false; try { new TextDecoder().decode('text'); } catch (error) { invalid = error instanceof TypeError; }
        if (!invalid) throw Error('invalid input');
    "#,
    );
}

#[test]
fn performance_marks_measures_and_clears_use_the_existing_clock() {
    let mut engine = Engine::new().unwrap();
    engine
        .eval(b"let fakeNow = 100; globalThis.performance = {now:() => fakeNow};", "clock.js", false)
        .unwrap();
    engine
        .eval(include_bytes!("../../../src/javascript_helpers.js"), "surf:helpers", false)
        .unwrap();
    engine
        .eval(
            r#"
            performance.mark('start');
            fakeNow = 125;
            performance.mark('end');
            const measure = performance.measure('work', 'start', 'end');
            if (measure.startTime !== 100 || measure.duration !== 25 || measure.entryType !== 'measure') throw Error('measure');
            if (performance.getEntriesByName('work')[0] !== measure) throw Error('lookup');
            if (performance.getEntriesByName('start', 'mark').length !== 1 || performance.getEntriesByType('measure').length !== 1) throw Error('type filter');
            performance.clearMarks('start');
            if (performance.getEntriesByType('mark').length !== 1) throw Error('clear mark');
            performance.clearMeasures('work');
            if (performance.getEntriesByName('work').length !== 0) throw Error('clear measure');
            "#.as_bytes(),
            "performance-test.js",
            false,
        )
        .unwrap();
}

#[test]
fn crypto_compat_supplies_monaco_ids_without_claiming_cryptographic_strength() {
    verify(
        r#"
        const bytes = new Uint8Array(16);
        if (crypto.getRandomValues(bytes) !== bytes) throw Error('return identity');
        if (bytes.some(value => value === undefined)) throw Error('unfilled bytes');
        const uuid = crypto.randomUUID();
        if (!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(uuid)) throw Error('uuid '+uuid);
        let rejected = false; try { crypto.getRandomValues(new Float32Array(2)); } catch (error) { rejected = error instanceof TypeError; }
        if (!rejected) throw Error('float array accepted');
    "#,
    );
}

#[test]
fn intl_shim_covers_word_segmentation_and_locale_formatters() {
    verify(
        r#"
        const words = [...new Intl.Segmenter('en', {granularity:'word'}).segment('hello, trueos')];
        if (words.map(item => item.segment).join('|') !== 'hello|, |trueos') throw Error('segments');
        if (!words[0].isWordLike || words[1].isWordLike) throw Error('word-like');
        if (Intl.Segmenter.supportedLocalesOf('en-US').length !== 1) throw Error('supported locales');
        if (String(new Intl.Locale('en-US')) !== 'en-US' || new Intl.Locale('en-US').language !== 'en') throw Error('locale');
        if (new Intl.Collator('en').compare('a', 'b') !== -1) throw Error('collator');
        if (new Intl.NumberFormat('en').format(42) !== '42') throw Error('number');
    "#,
    );
}
