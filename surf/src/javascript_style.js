    const styleObjects=new WeakMap(),styleNodes=new WeakMap(),computedObjects=new WeakMap(),computedKinds=new WeakMap();
    function styleNode(value){const node=styleNodes.get(value);if(!node)throw new TypeError('Illegal CSSStyleDeclaration invocation');return node;}
    function styleCall(value,action,name='',text='',priority=''){
        const node=styleNode(value),id=state(node).id;
        if(computedKinds.has(value)){
            if(action==='get')return request('computed',id,name)??'';
            if(action==='priority')return '';
            if(action==='names')return request('computedNames',id);
            if(action==='supports')return request('style',id,'supports',name,'','');
            return action==='text'?'':undefined;
        }
        return request('style',id,action,name,text,priority);
    }
    function cssName(name){
        if(name==='cssFloat')return 'float';
        if(name.startsWith('--'))return name;
        if(name.startsWith('webkit'))name='Webkit'+name.slice(6);
        if(name.startsWith('ms')&&/[A-Z]/.test(name[2]??''))name='Ms'+name.slice(2);
        return name.replace(/[A-Z]/g,c=>'-'+c.toLowerCase());
    }
    class CSSStyleDeclaration {
        constructor(){throw new TypeError('Illegal constructor');}
        get cssText(){return styleCall(this,'text');}
        set cssText(value){styleCall(this,'cssText','',value==null?'':string(value));}
        get length(){return styleCall(this,'names').length;}
        get parentRule(){styleNode(this);return null;}
        item(index){required(arguments,1);return styleCall(this,'names')[(+index)>>>0]??'';}
        getPropertyValue(name){required(arguments,1);return styleCall(this,'get',string(name))??'';}
        getPropertyPriority(name){required(arguments,1);return styleCall(this,'priority',string(name));}
        setProperty(name,value,priority=''){required(arguments,2);styleCall(this,'set',string(name),value==null?'':string(value),priority==null?'':string(priority));}
        removeProperty(name){required(arguments,1);return styleCall(this,'remove',string(name));}
        *[Symbol.iterator](){yield* styleCall(this,'names');}
    }
    Object.defineProperty(CSSStyleDeclaration.prototype,Symbol.toStringTag,{value:'CSSStyleDeclaration',configurable:true});
    Object.defineProperty(globalThis,'CSSStyleDeclaration',{value:CSSStyleDeclaration,writable:true,configurable:true});
    function inlineStyle(node){
        if(state(node).type!==1)throw new TypeError('Expected an Element');
        if(styleObjects.has(node))return styleObjects.get(node);
        const target=Object.create(CSSStyleDeclaration.prototype);
        const proxy=new Proxy(target,{
            get(target,key,receiver){
                if(typeof key!=='string'||Reflect.has(target,key))return Reflect.get(target,key,receiver);
                if(/^(0|[1-9][0-9]*)$/.test(key))return styleCall(proxy,'names')[Number(key)];
                const name=cssName(key);return !name.startsWith('--')&&styleCall(proxy,'supports',name)?styleCall(proxy,'get',name):undefined;
            },
            set(target,key,value,receiver){
                if(typeof key!=='string'||Reflect.has(target,key))return Reflect.set(target,key,value,receiver);
                if(/^(0|[1-9][0-9]*)$/.test(key))return false;
                const name=cssName(key);if(!name.startsWith('--'))styleCall(proxy,'set',name,value==null?'':string(value));return true;
            },
            has(target,key){return Reflect.has(target,key)||(typeof key==='string'&&!key.startsWith('--')&&styleCall(proxy,'supports',cssName(key)));},
        });
        styleNodes.set(proxy,node);styleObjects.set(node,proxy);return proxy;
    }
    function computedStyle(node){
        if(state(node).type!==1)throw new TypeError('Expected an Element');
        if(computedObjects.has(node))return computedObjects.get(node);
        const proxy=new Proxy(Object.create(CSSStyleDeclaration.prototype),{
            get(target,key,receiver){
                if(typeof key!=='string'||Reflect.has(target,key))return Reflect.get(target,key,receiver);
                if(/^(0|[1-9][0-9]*)$/.test(key))return styleCall(proxy,'names')[Number(key)];
                const name=cssName(key);return name.startsWith('--')||styleCall(proxy,'supports',name)?styleCall(proxy,'get',name):undefined;
            },
            has(target,key){return Reflect.has(target,key)||(typeof key==='string'&&(key.startsWith('--')||styleCall(proxy,'supports',cssName(key))));},
            set(){return false;},
            defineProperty(){return false;},
            deleteProperty(){return false;},
        });
        styleNodes.set(proxy,node);computedKinds.set(proxy,true);computedObjects.set(node,proxy);return proxy;
    }
    function getComputedStyle(element,pseudoElt=null){
        if(pseudoElt!==null&&pseudoElt!==undefined&&string(pseudoElt)!=='')
            throw new DOMException('Pseudo-element computed styles are not implemented','NotSupportedError');
        return computedStyle(element);
    }
    function innerTextOf(root){
        let output='';
        for(const child of root.childNodes){
            const type=child.nodeType;
            if(type===3){output+=child.data;continue;}
            if(type!==1)continue;
            const tag=child.tagName.toLowerCase();
            if(tag==='script'||tag==='style'||tag==='head'||tag==='template')continue;
            if(tag==='br'){output+='\n';continue;}
            const display=computedStyle(child).getPropertyValue('display');
            if(display==='none')continue;
            const text=innerTextOf(child);
            const block=display==='block'||display==='flex'||display==='grid'||tag==='p'||tag==='div'||tag==='section'||tag==='article'||tag==='header'||tag==='footer'||tag==='main';
            if(block&&text){
                if(output&&!output.endsWith('\n'))output+='\n';
                output+=text;
                if(!output.endsWith('\n'))output+='\n';
            }else output+=text;
        }
        return output;
    }
