    const fetchPending = new Map();
    class ResponseHeaders {
        constructor(contentType){this._contentType=contentType||'';}
        get(name){return string(name).toLowerCase()==='content-type'?(this._contentType||null):null;}
        has(name){return this.get(name)!==null;}
    }
    class Response {
        constructor(result){
            this.status=result.status|0;
            this.statusText=result.statusText||'';
            this.url=result.url||'';
            this.ok=this.status>=200&&this.status<300;
            this.ok=result.ok===true&&this.ok;
            this.headers=new ResponseHeaders(result.contentType);
            this._body=result.body==null?'':`${result.body}`;
            this.bodyUsed=false;
        }
        _consume(){if(this.bodyUsed)throw new TypeError('Response body has already been consumed');this.bodyUsed=true;return this._body;}
        text(){try{return Promise.resolve(this._consume());}catch(error){return Promise.reject(error);}}
        json(){try{return Promise.resolve(JSON.parse(this._consume()));}catch(error){return Promise.reject(error);}}
    }
    function fetchResource(input,init={}){
        return new Promise((resolve,reject)=>{
            let target,method='GET',body='';
            try{
                const source=input&&typeof input==='object'&&input.url!==undefined?input.url:input;
                target=new URL(string(source),document.baseURI).href;
                method=init&&init.method!==undefined?string(init.method).toUpperCase():'GET';
                if(init&&init.body!==undefined&&init.body!==null){
                    if(typeof init.body!=='string')throw new TypeError('Page fetch requires a string body');
                    body=init.body;
                }
            }catch(error){reject(error);return;}
            let handle;
            try{handle=request('fetchStart',method,target,body);}
            catch(error){reject(error);return;}
            fetchPending.set(handle,{resolve,reject});
        });
    }
    function receiveFetch(record){
        if(record.kind!=='__hull_fetch_receipt')return false;
        const pending=fetchPending.get(record.handle);
        if(!pending)return true;
        fetchPending.delete(record.handle);
        if(!record.transportOk||record.error){pending.reject(new TypeError(record.error||'Page fetch failed'));return true;}
        pending.resolve(new Response(record));
        return true;
    }
