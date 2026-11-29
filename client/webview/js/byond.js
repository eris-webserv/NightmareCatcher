"use strict";
(function(){try{
const fromCamel = (k) => k.replace(/([a-z])([A-Z])/g, (m,g1,g2)=>g1+'-'+g2.toLowerCase());
const _pm = (m)=>window.chrome.webview.postMessage(m);
if(!window.BYOND) window.BYOND = {
	winset: function(id, params) {
		var items=[],k,v;
		if(typeof id=='object') {params=id; id=null;}
		if(id) items.push('id='+encodeURIComponent(id));
		for(k in params) {if(params.hasOwnProperty(k)) {
			v = params[k];
			if(typeof(v) == 'object') {
				if(v.hasOwnProperty('value')) v = v.value;
				else if(v.isDefault) v = 'none';
				else continue;
			}
			items.push(encodeURIComponent(fromCamel(k))+'='+encodeURIComponent(v));
		}}
		_pm('byond://winset?'+items.join('&'));
	},
	winget: function(id, props) {
		var items=[];
		if(!Array.isArray(props)) props=[props];
		props = props.map(fromCamel).map(encodeURIComponent);
		items.push('callback=_bwgcb');
		if(id) items.push('id='+encodeURIComponent(id));
		items.push('property='+props.join(','));
		return new Promise((rs)=>{
			window._bwgcb = function(result) {rs(result);}
			_pm('byond://winget?'+items.join('&'));
		});
	},
	topic: function(params) {
		var items=[],k;
		for(k in params) {if(params.hasOwnProperty(k)) {
			items.push(encodeURIComponent(fromCamel(k))+'='+encodeURIComponent(params[k]));
		}}
		_pm('byond://?'+items.join('&'));
	},
	command: function(c) {_pm('byond://winset?command='+encodeURIComponent(c));}
};
window.dispatchEvent(new CustomEvent('byond-ready'));
document.dispatchEvent(new CustomEvent('byond-ready'));
}catch(_){console.log(_);}   })()
