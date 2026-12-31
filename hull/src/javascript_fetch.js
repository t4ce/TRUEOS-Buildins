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
            let finished=false;
            const deadline=performance.now()+30000;
            const poll=()=>{
                if(finished)return;
                let state;
                try{state=request('fetchPoll',handle);}
                catch(error){finished=true;reject(error);return;}
                if(state&&state.pending){
                    if(performance.now()>=deadline){
                        finished=true;
                        try{request('fetchCancel',handle);}catch(_){}
                        reject(new TypeError('Page fetch timed out'));
                    }else setTimeout(poll,16);
                    return;
                }
                finished=true;
                if(!state||!state.ok){reject(new TypeError(state&&state.error?state.error:'Page fetch failed'));return;}
                resolve(new Response(state));
            };
            poll();
        });
    }
