// Hands a web link to the app through its URL scheme. Nothing is sent anywhere else.
function send(url) {
  // a video element's source can be a blob: address, which means nothing outside the page
  if (/^https?:\/\//i.test(url || '')) chrome.tabs.update({ url: 'reelhaul://add?url=' + encodeURIComponent(url) });
}

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.create({ id: 'send', title: 'Send to Reelhaul', contexts: ['page', 'link', 'video', 'audio'] });
});
chrome.contextMenus.onClicked.addListener(info => {
  send([info.linkUrl, info.srcUrl, info.pageUrl].find(u => /^https?:/i.test(u || '')));
});
chrome.action.onClicked.addListener(tab => send(tab.url));
