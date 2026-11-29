"use strict";
function ByondStorage(type, data) {
	var storage={},synced,waiting=[],T=this;
	function assertStr(item) {if(typeof(item)!=='string') throw type+'Storage: item must be a string.';};
	function update() {window.chrome.webview.postMessage(`byondStorage.${type}
update
${JSON.stringify(storage)}`);}
	function ready() {synced=true; let fn,wl=waiting; waiting=[]; for(fn of wl) fn(T); document.dispatchEvent(new CustomEvent('byondstorageupdated',{detail:type}));}
	this.hasItem = (item) => storage.hasOwnProperty(item);
	this.setItem = function(item,value) {assertStr(item); storage[item]=value; update();};
	this.getItem = function(item) {assertStr(item); return this.hasItem(item)?storage[item]:null;};
	this.removeItem = function(item) {assertStr(item); if(this.hasItem(item)) {delete storage[item]; update();}};
	this.clear = function() {storage={}; update();};
	this.sync = ()=>new Promise((rs)=>{waiting.push(rs); if(synced) {synced=false; window.chrome.webview.postMessage(`byondStorage.${type}
sync`);}});
	this.fill = function(data) {
		storage={};
		if(data) {
			try {storage=JSON.parse(data); if(!storage || typeof(storage) !== 'object' || Array.isArray(storage)) storage={};}
			catch(_) {console.log(_);}
		}
        ready();
	};
	this.fill(data);
}

