// Trusted URL binding. Rust parses/serializes URL and form data; JS retains
// object identity, Web IDL string coercion, callbacks and live list iteration.
function installURL(request) {
    'use strict';
    const urls=new WeakMap(), queries=new WeakMap(), iterators=new WeakMap();
    const apply=Reflect.apply, wellFormed=String.prototype.toWellFormed;
    const define=Object.defineProperty, proto=Object.setPrototypeOf, ownKeys=Reflect.ownKeys;
    const descriptor=Object.getOwnPropertyDescriptor, arraySort=Array.prototype.sort;
    const limit=4096;
    function required(args,n){if(args.length<n)throw new TypeError(`Expected ${n} argument(s)`);}
    function usv(value){return apply(wellFormed,`${value}`,[]);}
    function call(op,...args){return request('url',op,...args);}
    function urlState(value){const state=urls.get(value);if(!state)throw new TypeError('Illegal URL invocation');return state;}
    function queryState(value){const state=queries.get(value);if(!state)throw new TypeError('Illegal URLSearchParams invocation');return state;}
    function pairsTransport(entries){
        const result=[];for(const [k,v]of entries){const pair=[k,v];proto(pair,null);result.push(pair);}proto(result,null);return result;
    }
    function serialize(entries){return call('querySerialize',pairsTransport(entries));}
    function parsed(value,base){const input=usv(value);const relative=base===undefined?null:usv(base);return call('parse',input,relative);}
    function updateURL(state,parts){
        state.parts=parts;
        if(state.params)queryState(state.params).entries=call('queryParse',parts.search);
    }
    function mutate(state,entries){
        if(entries.length>limit)throw new RangeError('URLSearchParams pair budget exceeded');
        // Validate/serialize before publishing. Preserve the same params object
        // across href/search replacement; iterators read its current list.
        const encoded=serialize(entries);
        if(state.owner)state.owner.parts=call('set',state.owner.parts.href,'search',encoded?`?${encoded}`:'');
        state.entries=entries;
    }
    class URL {
        constructor(input,base=undefined){required(arguments,1);const parts=parsed(input,base);if(parts===null)throw new TypeError('Invalid URL');urls.set(this,{parts,params:null});}
        get origin(){return urlState(this).parts.origin;}
        get searchParams(){const s=urlState(this);if(!s.params){s.params=new URLSearchParams(s.parts.search);queryState(s.params).owner=s;}return s.params;}
        toString(){return urlState(this).parts.href;}
        toJSON(){return urlState(this).parts.href;}
        static canParse(input,base=undefined){required(arguments,1);return parsed(input,base)!==null;}
        static parse(input,base=undefined){required(arguments,1);const parts=parsed(input,base);if(parts===null)return null;const result=Object.create(URL.prototype);urls.set(result,{parts,params:null});return result;}
    }
    for(const name of ['href','protocol','username','password','host','hostname','port','pathname','search','hash'])define(URL.prototype,name,{
        get(){return urlState(this).parts[name];},
        set(value){const state=urlState(this);const text=usv(value);updateURL(state,call('set',state.parts.href,name,text));},
        enumerable:true,configurable:true,
    });
    function object(value){return value!==null&&(typeof value==='object'||typeof value==='function');}
    function iterableWith(iterator){return {[Symbol.iterator](){return iterator;}};}
    class URLSearchParams {
        constructor(init=undefined){
            const state={entries:[],owner:null};queries.set(this,state);
            if(init===undefined)return;
            if(object(init)){
                const method=init[Symbol.iterator];
                if(method!=null){
                    if(typeof method!=='function')throw new TypeError('Expected an iterator');
                    for(const entry of iterableWith(apply(method,init,[]))){
                        if(!object(entry))throw new TypeError('Expected a name/value sequence');
                        const entryMethod=entry[Symbol.iterator];if(typeof entryMethod!=='function')throw new TypeError('Expected a name/value sequence');
                        const pair=[];for(const value of iterableWith(apply(entryMethod,entry,[]))){if(pair.length===2)throw new TypeError('Expected sequence with length 2');pair.push(value);}
                        if(pair.length!==2)throw new TypeError('Expected sequence with length 2');state.entries.push([usv(pair[0]),usv(pair[1])]);
                        if(state.entries.length>limit)throw new RangeError('URLSearchParams pair budget exceeded');
                    }
                }else{
                    const record=new Map();
                    for(const key of ownKeys(init)){
                        const d=descriptor(init,key);if(d&&d.enumerable){record.set(usv(key),usv(init[key]));if(record.size>limit)throw new RangeError('URLSearchParams pair budget exceeded');}
                    }
                    state.entries=[...record];
                }
                serialize(state.entries);
            }else state.entries=call('queryParse',usv(init));
        }
        get size(){return queryState(this).entries.length;}
        append(name,value){const state=queryState(this);required(arguments,2);const key=usv(name),text=usv(value);mutate(state,[...state.entries,[key,text]]);}
        delete(name,value=undefined){const state=queryState(this);required(arguments,1);const key=usv(name),text=value===undefined?undefined:usv(value);mutate(state,state.entries.filter(([k,v])=>k!==key||(text!==undefined&&v!==text)));}
        get(name){const state=queryState(this);required(arguments,1);const key=usv(name);const pair=state.entries.find(([k])=>k===key);return pair?pair[1]:null;}
        getAll(name){const state=queryState(this);required(arguments,1);const key=usv(name);return state.entries.filter(([k])=>k===key).map(([,v])=>v);}
        has(name,value=undefined){const state=queryState(this);required(arguments,1);const key=usv(name),text=value===undefined?undefined:usv(value);return state.entries.some(([k,v])=>k===key&&(text===undefined||v===text));}
        set(name,value){
            const state=queryState(this);required(arguments,2);const key=usv(name),text=usv(value);let found=false;const result=[];
            for(const [k,v]of state.entries){if(k!==key)result.push([k,v]);else if(!found){result.push([key,text]);found=true;}}
            if(!found)result.push([key,text]);mutate(state,result);
        }
        sort(){const state=queryState(this);const sorted=state.entries.slice();apply(arraySort,sorted,[(a,b)=>a[0]<b[0]?-1:a[0]>b[0]?1:0]);mutate(state,sorted);}
        toString(){return serialize(queryState(this).entries);}
        forEach(callback,thisArg=undefined){const state=queryState(this);if(typeof callback!=='function')throw new TypeError('Expected callback');for(let i=0;i<state.entries.length;i++){const[k,v]=state.entries[i];apply(callback,thisArg,[v,k,this]);}}
        entries(){return iterator(queryState(this),'entries');}
        keys(){return iterator(queryState(this),'keys');}
        values(){return iterator(queryState(this),'values');}
    }
    const iteratorPrototype=Object.create(Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]())));
    define(iteratorPrototype,Symbol.toStringTag,{value:'URLSearchParams Iterator',configurable:true});
    define(iteratorPrototype,'next',{value:function next(){
        const it=iterators.get(this);if(!it)throw new TypeError('Illegal URLSearchParams iterator invocation');
        if(it.done||it.index>=it.state.entries.length){it.done=true;return{value:undefined,done:true};}
        const[k,v]=it.state.entries[it.index++];return{value:it.type==='keys'?k:it.type==='values'?v:[k,v],done:false};
    },writable:true,configurable:true});
    function iterator(state,type){const result=Object.create(iteratorPrototype);iterators.set(result,{state,type,index:0,done:false});return result;}
    define(URLSearchParams.prototype,Symbol.iterator,{value:URLSearchParams.prototype.entries,writable:true,configurable:true});
    for(const name of ['canParse','parse']){const d=descriptor(URL,name);d.enumerable=true;define(URL,name,d);}
    const blobs=new WeakMap(),objectUrls=new Map();
    const maxBlobBytes=4*1024*1024,maxObjectUrls=128,maxObjectBytes=16*1024*1024;
    let nextObjectUrl=1,objectUrlBytes=0;
    function utf8Encode(text){
        if(text.length>maxBlobBytes)throw new RangeError('Blob exceeds 4 MiB budget');
        const out=new Uint8Array(text.length*3);let pos=0;
        for(let i=0;i<text.length;i++){
            let code=text.charCodeAt(i);
            if(code<0x80){out[pos++]=code;}
            else if(code<0x800){out[pos++]=0xc0|(code>>6);out[pos++]=0x80|(code&0x3f);}
            else if(code>=0xd800&&code<=0xdbff&&i+1<text.length){
                const low=text.charCodeAt(i+1);
                if(low>=0xdc00&&low<=0xdfff){
                    i++;const cp=0x10000+((code-0xd800)<<10)+(low-0xdc00);
                    out[pos++]=0xf0|(cp>>18);out[pos++]=0x80|((cp>>12)&0x3f);out[pos++]=0x80|((cp>>6)&0x3f);out[pos++]=0x80|(cp&0x3f);
                    continue;
                }
                out[pos++]=0xef;out[pos++]=0xbf;out[pos++]=0xbd;
            }else if(code>=0xd800&&code<=0xdfff){
                out[pos++]=0xef;out[pos++]=0xbf;out[pos++]=0xbd;
            }else{
                out[pos++]=0xe0|(code>>12);out[pos++]=0x80|((code>>6)&0x3f);out[pos++]=0x80|(code&0x3f);
            }
            if(pos>maxBlobBytes)throw new RangeError('Blob exceeds 4 MiB budget');
        }
        return out.slice(0,pos);
    }
    function utf8Decode(bytes){
        let out='',i=0;
        while(i<bytes.length){
            const b0=bytes[i++];
            if(b0<0x80){out+=String.fromCharCode(b0);continue;}
            if((b0&0xe0)===0xc0&&i<bytes.length){out+=String.fromCharCode(((b0&0x1f)<<6)|(bytes[i++]&0x3f));continue;}
            if((b0&0xf0)===0xe0&&i+1<bytes.length){out+=String.fromCharCode(((b0&0x0f)<<12)|((bytes[i++]&0x3f)<<6)|(bytes[i++]&0x3f));continue;}
            if((b0&0xf8)===0xf0&&i+2<bytes.length){
                const cp=((b0&0x07)<<18)|((bytes[i++]&0x3f)<<12)|((bytes[i++]&0x3f)<<6)|(bytes[i++]&0x3f);
                const adj=cp-0x10000;out+=String.fromCharCode(0xd800|(adj>>10),0xdc00|(adj&0x3ff));continue;
            }
            out+='\ufffd';
        }
        return out;
    }
    function blobBytes(value){const data=blobs.get(value);if(!data)throw new TypeError('Illegal Blob invocation');return data;}
    class Blob {
        constructor(parts=undefined,options=undefined){
            const chunks=[];let total=0;
            if(parts!==undefined){
                if(!object(parts)||typeof parts[Symbol.iterator]!=='function')throw new TypeError('Blob parts must be iterable');
                for(const part of parts){
                    let bytes;
                    if(blobs.has(part))bytes=blobs.get(part).bytes;
                    else if(part instanceof ArrayBuffer)bytes=new Uint8Array(part);
                    else if(ArrayBuffer.isView(part))bytes=new Uint8Array(part.buffer,part.byteOffset,part.byteLength);
                    else bytes=utf8Encode(usv(part));
                    total+=bytes.byteLength;
                    if(total>maxBlobBytes)throw new RangeError('Blob exceeds 4 MiB budget');
                    chunks.push(bytes);
                }
            }
            const merged=new Uint8Array(total);let offset=0;
            for(const chunk of chunks){merged.set(chunk,offset);offset+=chunk.byteLength;}
            const rawType=options&&typeof options==='object'&&options.type!==undefined?`${options.type}`.toLowerCase():'';
            const type=/^[\x20-\x7e]*$/.test(rawType)?rawType:'';
            blobs.set(this,{bytes:merged,type});
        }
        get size(){return blobBytes(this).bytes.byteLength;}
        get type(){return blobBytes(this).type;}
        slice(start=0,end=undefined,contentType=''){
            const data=blobBytes(this);const len=data.bytes.byteLength;
            let s=start<0?Math.max(len+start,0):Math.min(start|0,len);
            let e=end===undefined?len:(end<0?Math.max(len+end,0):Math.min(end|0,len));
            const sliced=data.bytes.slice(s,Math.max(s,e));
            const b=Object.create(Blob.prototype);
            const rawType=contentType===undefined?'':`${contentType}`.toLowerCase();
            blobs.set(b,{bytes:sliced,type:/^[\x20-\x7e]*$/.test(rawType)?rawType:''});
            return b;
        }
        async text(){return utf8Decode(blobBytes(this).bytes);}
        async arrayBuffer(){const copy=blobBytes(this).bytes.slice();return copy.buffer;}
        async bytes(){return blobBytes(this).bytes.slice();}
    }
    define(URL,'createObjectURL',{value:function createObjectURL(obj){
        required(arguments,1);
        const data=blobBytes(obj);
        if(objectUrls.size>=maxObjectUrls||objectUrlBytes+data.bytes.byteLength>maxObjectBytes){
            const err=new Error('Object URL quota exceeded');err.name='QuotaExceededError';throw err;
        }
        const origin=globalThis.location&&typeof globalThis.location.origin==='string'?globalThis.location.origin:'null';
        const url=`blob:${origin}/surf-${nextObjectUrl++}`;
        objectUrls.set(url,data);objectUrlBytes+=data.bytes.byteLength;
        return url;
    },writable:true,configurable:true,enumerable:true});
    define(URL,'revokeObjectURL',{value:function revokeObjectURL(url){
        required(arguments,1);
        const key=usv(url),data=objectUrls.get(key);
        if(data){objectUrls.delete(key);objectUrlBytes=Math.max(0,objectUrlBytes-data.bytes.byteLength);}
    },writable:true,configurable:true,enumerable:true});
    define(URL,'__surfObjectUrlText',{value:function(url){
        const data=objectUrls.get(usv(url));
        return data?utf8Decode(data.bytes):null;
    },configurable:true});
    for(const Constructor of [URL,URLSearchParams,Blob]){
        define(Constructor.prototype,Symbol.toStringTag,{value:Constructor.name,configurable:true});
        // Web IDL prototype members are enumerable, unlike class syntax defaults.
        for(const key of Object.getOwnPropertyNames(Constructor.prototype))if(key!=='constructor'){
            const d=descriptor(Constructor.prototype,key);d.enumerable=true;define(Constructor.prototype,key,d);
        }
        define(globalThis,Constructor.name,{value:Constructor,writable:true,configurable:true});
    }
}
