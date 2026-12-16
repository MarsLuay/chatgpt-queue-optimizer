const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const engine = require('../rust-queue-bridge.js');

test('Lite imports and queues only within the selected Firefox container', async () => {
    const root = path.join(__dirname, '..');
    const { instance } = await WebAssembly.instantiate(fs.readFileSync(path.join(root, 'optimizer_queue.wasm')));
    engine.install(instance.exports);
    const elements = new Map();
    const node = () => ({
        value: '', textContent: '', disabled: false, children: [], attributes: new Map(),
        replaceChildren(...children) { this.children = children; this.value = children[0]?.value || ''; },
        append(...children) { this.children.push(...children); },
        appendChild(child) { this.children.push(child); child.parentNode = this; return child; },
        setAttribute(name, value) { this.attributes.set(name, String(value)); },
        getAttribute(name) { return this.attributes.get(name) ?? null; },
        querySelectorAll(selector) {
            const found = [];
            const visit = parent => {
                for (const child of parent.children || []) {
                    if (selector === '[data-reset-at]' && child.attributes?.has('data-reset-at')) found.push(child);
                    visit(child);
                }
            };
            visit(this);
            return found;
        }
    });
    const document = {
        getElementById(id) {
            if (!elements.has(id)) elements.set(id, node());
            return elements.get(id);
        },
        createElement: node,
        createTextNode: text => text
    };
    const accountA = 'firefox-container-1';
    const accountB = 'firefox-container-2';
    const url = 'https://chatgpt.com/c/shared-id';
    const tab = {
        id: 2, title: 'Second account', url, cookieStoreId: accountB, status: 'complete'
    };
    const all = [{ ...tab, id: 1, cookieStoreId: accountA, title: 'First account' }, tab];
    const storage = {};
    const emails = new Map([[1,'first@example.com'],[2,'second@example.com']]);
    const events = new Map();
    const containers = [
        { cookieStoreId: accountA, name: 'ChatGPT Lite 1' },
        { cookieStoreId: accountB, name: 'ChatGPT Lite 2' },
        { cookieStoreId: 'firefox-container-8', name: 'Banking' },
        { cookieStoreId: 'firefox-container-9', name: 'Shopping' }
    ];
    const requests = [];
    const opened = [];
    const invoke = async (method, ...args) => {
        switch (method) {
        case 'syncGet': return args[0];
        case 'localGet': return Object.fromEntries(args[0].map(key => [key, storage[key]]));
        case 'localSet': Object.assign(storage, args[0]); return undefined;
        case 'tabQuery': return all;
        case 'tabCreate': {
            const created = { ...tab, id:100+opened.length, cookieStoreId:args[0].cookieStoreId, url:args[0].url };
            opened.push(created);
            return created;
        }
        case 'tabUpdate': {
            const created = opened.find(item=>item.id===args[0]);
            if (created) Object.assign(created,args[1]);
            return created;
        }
        case 'tabGet': return all.find(candidate => candidate.id === args[0]);
        case 'containerQuery': return containers;
        case 'containerCreate': {
            const created = { ...args[0], cookieStoreId:'firefox-container-10' };
            containers.push(created);
            return created;
        }
        case 'tabSend': return { identity: { provider:'chatgpt', type:'existing', conversationId:'shared-id', key:'chatgpt:c:shared-id' } };
        case 'runtimeSend':
            requests.push(args[0]);
            return { ok:true, jobs:{} };
        default: throw new Error('Unexpected browser operation ' + method);
        }
    };
    // The generated host injects the sidebar collector and usage reader into a matching account tab.
    let usagePayload = {
        plan_type:'plus',
        rate_limit:{
            primary_window:{used_percent:40,reset_at:Math.floor(Date.now()/1000)+5*60*60,limit_window_seconds:5*60*60},
            secondary_window:{used_percent:15,reset_at:Math.floor(Date.now()/1000)+6*24*60*60,limit_window_seconds:7*24*60*60}
        }
    };
    const browserApi = {
        invoke,
        inject: async ({target,func}) => {
            if (func?.name === 'readChatGPTEmailInPage') {
                const email = emails.get(target.tabId);
                if (!email) return [{result:{known:true,email:null}}];
                // Return only the projected email, never an account token.
                return [{result:{known:true,email}}];
            }
            assert.equal(target.tabId, tab.id);
            if (func?.name === 'readChatGPTUsageInPage') return [{ result: await func() }];
            return [{ result:[{url:'https://chatgpt.com/c/older-chat',title:'Older chat'}] }];
        }
    };
    const oldApi = globalThis.CpoBrowserApi;
    globalThis.CpoBrowserApi = browserApi;
    try {
        vm.runInNewContext(fs.readFileSync(path.join(root, 'lite.js'), 'utf8'), {
            document, URL, URLSearchParams, window:{location:{search:'?account=firefox-container-2&conversation=%2Fc%2Fshared-id'},addEventListener:(name,fn)=>events.set(name,fn)}, setTimeout, CpoQueueEngine:engine, CpoBrowserApi:browserApi,
            Option: function Option(text, value) { this.text = text; this.value = value; this.attributes = new Map(); this.setAttribute=(name,value)=>this.attributes.set(name,value); this.getAttribute=name=>this.attributes.get(name); },
            location: { origin:'https://chatgpt.com' },
            fetch: async (url, options) => {
                assert.equal(options.credentials, 'include');
                if (url === 'https://chatgpt.com/api/auth/session') {
                    return { ok:true, status:200, json:async () => ({accessToken:'ephemeral-session-token',account:{id:'acct-test'}}) };
                }
                assert.equal(url, 'https://chatgpt.com/backend-api/wham/usage');
                if (!options.headers?.authorization) return { ok:false, status:401 };
                assert.equal(options.headers.authorization, 'Bearer ephemeral-session-token');
                assert.equal(options.headers['ChatGPT-Account-Id'], 'acct-test');
                return { ok:true, status:200, json:async () => usagePayload };
            },
            setInterval: () => 1, clearInterval: () => {},
            chrome: { runtime:{getManifest:()=>({manifest_version:2})}, storage:{onChanged:{addListener(){}}} }
        });
        await new Promise(setImmediate);
        const el = document.getElementById;
        const account = el('account');
        assert.equal(account.children.find(option => option.value === accountB).text, 'second@example.com');
        assert.deepEqual(Array.from(account.children, option => option.text), ['Default account','first@example.com','second@example.com']);
        assert.equal(storage['liteAccountEmail:' + accountA], 'first@example.com');
        assert.equal(storage['liteAccountEmail:' + accountB], 'second@example.com');
        emails.set(2,'updated@example.com');
        await events.get('focus')();
        assert.equal(account.children.find(option => option.value === accountB).text, 'updated@example.com');
        emails.delete(2);
        await events.get('focus')();
        assert.equal(account.children.find(option => option.value === accountB).text, 'Account 2');
        assert.equal(storage['liteAccountEmail:' + accountB], null);
        emails.set(2,'second@example.com');
        await events.get('focus')();
        assert.equal(account.value, accountB);
        assert.equal(el('conversation').value, url);
        assert.equal(el('chat-heading').textContent, 'Second account');
        assert.deepEqual(Array.from(el('recent-chats').children, row => row.textContent), ['Second account','Older chat']);
        assert.equal(el('recent-chats').children[0].getAttribute('aria-current'), 'true');
        el('recent-chats').children[1].onclick();
        assert.equal(el('conversation').value, 'https://chatgpt.com/c/older-chat');
        assert.equal(el('chat-heading').textContent, 'Older chat');
        await el('pin').onclick();
        assert.deepEqual(Array.from(storage['litePinned:' + accountB]), ['older-chat']);
        assert.equal(storage['litePinned:' + accountA], undefined);
        assert.equal(el('pinned-chats').children[0].textContent, 'Older chat');
        el('chat-search').value = 'second';
        el('chat-search').oninput();
        assert.equal(el('pinned-chats').children.length, 0);
        assert.equal(el('recent-chats').children.length, 1);
        el('chat-search').value = '';
        el('chat-search').oninput();
        el('recent-chats').children[0].onclick();
        assert.equal(el('conversation').value, url);
        assert.equal(el('usage-windows').children.length, 2);
        assert.equal(el('usage-windows').children[0].children[0].textContent, '5-hour window');
        assert.match(el('usage-windows').children[0].children[2].textContent, /40.0% used/);
        assert.equal(el('usage-windows').children[1].children[0].textContent, 'Weekly window');
        assert.match(el('usage-status').textContent, /Plan: plus/);
        usagePayload = {
            plan_type:'plus',
            rate_limits:{
                primary_window:{used_percent:12,reset_at:Math.floor(Date.now()/1000)+6*24*60*60,limit_window_seconds:7*24*60*60},
                secondary_window:null
            }
        };
        await el('usage-refresh').onclick();
        assert.match(el('usage-windows').children[0].children[1].textContent, /not returned/);
        assert.equal(el('usage-windows').children[1].children[0].textContent, 'Weekly window');
        assert.match(el('usage-windows').children[1].children[2].textContent, /12.0% used/);
        await el('home').onclick();
        assert.equal(opened[0].cookieStoreId, accountB);
        assert.equal(new URL(opened[0].url).searchParams.get('cpo-full-site'), '1');
        await el('refresh').onclick();
        assert.deepEqual(Array.from(storage['liteConversations:' + accountB], row => row.title), ['Second account','Older chat']);
        assert.equal(storage['liteConversations:' + accountA], undefined);
        el('prompts').value = 'First prompt\n---\nSecond prompt';
        el('queue').onsubmit({preventDefault(){}});
        await new Promise(setImmediate);
        const queued = requests.find(request => request.action === 'startSequence');
        assert.equal(queued.tabId, tab.id);
        assert.deepEqual(Array.from(queued.messages), ['First prompt','Second prompt']);
        assert.equal(storage['liteManagedTab:2'].store, accountB);
        await el('login-account').onclick();
        assert.equal(opened.at(-1).cookieStoreId, accountB);
        assert.equal(new URL(opened.at(-1).url).pathname, '/auth/login');
        assert.equal(new URL(opened.at(-1).url).searchParams.get('cpo-full-site'), '1');
        assert.equal(storage['liteLoginTab:' + opened.at(-1).id].store,accountB);
        await el('add-account').onclick();
        const added = 'firefox-container-10';
        assert.equal(account.value, added);
        assert.equal(storage.liteSelectedAccount, added);
        assert.equal(account.children.find(option => option.value === added).text, 'Account 3');
        assert.equal(opened.at(-1).cookieStoreId, added);
        assert.equal(new URL(opened.at(-1).url).pathname, '/auth/login');
        assert.equal(el('conversation').value, '');
        assert.equal(el('recent-chats').children.length, 0);
        assert.equal(storage['liteConversations:' + added].length, 0);
        assert.deepEqual(Array.from(storage['litePinned:' + accountB]), ['older-chat']);
        account.value = accountB;
        await account.onchange();
        assert.equal(storage.liteSelectedAccount, accountB);
        assert.equal(el('recent-chats').children[0].textContent, 'Second account');
        await el('scheduled-tasks').onclick();
        assert.equal(opened.at(-1).cookieStoreId, accountB);
        assert.equal(new URL(opened.at(-1).url).origin, 'https://chatgpt.com');
        assert.equal(new URL(opened.at(-1).url).pathname, '/schedules');
        assert.equal(new URL(opened.at(-1).url).searchParams.get('cpo-full-site'), '1');
        account.value = added;
        await account.onchange();
        await el('scheduled-tasks').onclick();
        assert.equal(opened.at(-1).cookieStoreId, added);
        assert.equal(new URL(opened.at(-1).url).pathname, '/schedules');
        await el('dots').onclick();
        assert.equal(opened.at(-1).cookieStoreId, added);
        assert.equal(new URL(opened.at(-1).url).origin, 'https://chatgpt.com');
        assert.equal(new URL(opened.at(-1).url).pathname, '/dots');
        assert.equal(new URL(opened.at(-1).url).searchParams.get('cpo-full-site'), '1');
        const otherDots = opened.at(-1);
        all.push(otherDots);
        account.value = accountB;
        await account.onchange();
        await el('dots').onclick();
        assert.equal(opened.at(-1).cookieStoreId, accountB);
        assert.equal(new URL(opened.at(-1).url).pathname, '/dots');
        const existingDots = {...opened.at(-1), url:'https://chatgpt.com/dots/'};
        all.push(existingDots);
        const before = opened.length;
        await el('dots').onclick();
        assert.equal(opened.length,before);
        assert.equal(opened.at(-1).active,true);
        assert.ok(fs.readFileSync(path.join(root,'lite.html'),'utf8').indexOf('id="scheduled-tasks"') <
            fs.readFileSync(path.join(root,'lite.html'),'utf8').indexOf('id="dots"'));
    } finally {
        globalThis.CpoBrowserApi = oldApi;
    }
});
