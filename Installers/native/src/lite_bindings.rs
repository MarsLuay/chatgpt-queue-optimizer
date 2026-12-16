//! Generate the Lite workspace's browser and DOM effects.
use super::Result;
use std::{fs, path::Path};

pub const OUTPUT: &str = "lite.js";

pub fn generate(stage: &Path) -> Result<()> {
    fs::write(stage.join(OUTPUT), HOST)?;
    Ok(())
}

const HOST: &str = r####"(() => {
    'use strict';
    const engine = globalThis.CpoQueueEngine;
    const invoke = (...args) => globalThis.CpoBrowserApi.invoke(...args);
    const el = id => document.getElementById(id);
    const workspace = el('workspace');
    const account = el('account');
    const conversation = el('conversation');
    const firefox = chrome.runtime.getManifest().manifest_version === 2;
    const defaultStore = firefox ? 'firefox-default' : 'profile';
    const storeOf = tab => firefox ? tab?.cookieStoreId : defaultStore;
    const namespace = 'liteConversations:';
    const accountKey = 'liteAccounts';
    const selectedAccountKey = 'liteSelectedAccount';
    const containerPrefix = 'ChatGPT Lite ';
    const emailKey = store => 'liteAccountEmail:' + store;
    const loginTabKey = id => 'liteLoginTab:' + id;
    const isContainerStore = store => /^firefox-container-\d+$/.test(store || '');
    const markerKey = tabId => 'liteManagedTab:' + tabId;
    const navigation = new URLSearchParams(window.location.search);
    const requestedChat = navigation.get('conversation');
    let enabled = false;
    let accountStores = new Set([defaultStore]);
    let busy = false;
    let usageTimer = null;
    let visibleRows = [];
    let pinnedIds = new Set();
    const pinKey = store => 'litePinned:' + store;

    function renderSidebar() {
        const query = el('chat-search').value.trim().toLowerCase();
        const current = visibleRows.find(row => row.url === conversation.value);
        const selected = current ? conversationUrl(current.url) : null;
        const pinned = [];
        const recent = [];
        for (const row of visibleRows) {
            if (query && !row.title.toLowerCase().includes(query)) continue;
            const button = document.createElement('button');
            button.type = 'button';
            button.className = 'chat-row';
            button.textContent = row.title;
            button.title = row.title;
            button.setAttribute('aria-current', String(row.url === conversation.value));
            button.onclick = () => {
                if (!enabled || busy) return;
                conversation.value = row.url;
                renderSidebar();
                const next = [...el('pinned-chats').children, ...el('recent-chats').children]
                    .find(node => node.getAttribute('aria-current') === 'true');
                next?.focus?.();
            };
            (pinnedIds.has(conversationUrl(row.url)?.id) ? pinned : recent).push(button);
        }
        el('pinned-chats').replaceChildren(...pinned);
        el('recent-chats').replaceChildren(...recent);
        el('pinned-section').hidden = !pinned.length;
        el('chat-empty').hidden = !!(pinned.length || recent.length);
        el('chat-empty').textContent = query ? 'No matching chats.' : 'No saved conversations. Open ChatGPT and refresh chats to import visible history.';
        el('chat-heading').textContent = current?.title || 'Where should we begin?';
        el('chat-hint').textContent = selected ? 'Open the full conversation or queue prompts without keeping its tab active.' : 'Select a chat to queue prompts or open it in ChatGPT.';
        el('open').disabled = !selected;
        el('pin').disabled = !selected;
        el('queue-submit').disabled = !selected;
        el('pin').textContent = selected && pinnedIds.has(selected.id) ? 'Unpin chat' : 'Pin chat';
    }

    async function togglePin() {
        const store = account.value;
        const chat = selectedChat();
        const next = new Set(pinnedIds);
        if (next.has(chat.id)) next.delete(chat.id);
        else next.add(chat.id);
        await invoke('localSet', {[pinKey(store)]:Array.from(next)});
        if (account.value !== store) return;
        pinnedIds = next;
        renderSidebar();
    }

    function status(message) {
        el('status').textContent = message;
    }

    function conversationUrl(value) {
        try {
            const url = new URL(value, 'https://chatgpt.com');
            if (url.protocol !== 'https:' || url.username || url.password ||
                engine.providerHost(url.hostname) !== 1 || url.port) return null;
            const route = engine.providerRoute(1, url.pathname);
            if (route?.type !== 'existing') return null;
            const id = route.conversationId;
            const path = url.pathname.replace(/\/$/, '');
            if (!path.endsWith('/c/' + id)) return null;
            return { url: 'https://chatgpt.com' + path, id, key: 'chatgpt:c:' + id };
        } catch { return null; }
    }

    function target(tab, store, chat, liveIdentity = null) {
        const facts = Number(conversationUrl(tab?.url || tab?.pendingUrl || '')?.id === chat.id) |
            (Number(storeOf(tab) === store) << 1) | (Number(!!tab?.id && !tab.incognito) << 2) |
            (Number(tab?.status === 'complete' && !tab.discarded) << 3) |
            (Number(liveIdentity?.key === chat.key) << 4);
        return engine.call('cpo_lite_target', [Number(liveIdentity !== null), facts]) === 1;
    }

    function accountLabel(store) {
        if (store === defaultStore) return firefox ? 'Default account' : 'This browser profile';
        return 'Account ' + store.replace(/^firefox-container-/, '');
    }

    function createTab(url, active, store) {
        const full = new URL(url);
        full.searchParams.set('cpo-full-site','1');
        return invoke('tabCreate', firefox ? {url:full.href, active, cookieStoreId:store} : {url:full.href, active});
    }

    const tabs = () => invoke('tabQuery', {});
    const send = request => invoke('runtimeSend', request);
    const rowsFor = async store => {
        const key = namespace + store;
        const saved = (await invoke('localGet', [key]))?.[key];
        return Array.isArray(saved) ? saved : [];
    };

    function selectedChat() {
        const chat = conversationUrl(conversation.value);
        if (!chat) throw new Error('Select a saved conversation first.');
        return chat;
    }

    // The injected function returns only the email, never the session object,
    // access token, cookies, or password. The fetch runs in the tab's own store.
    async function readChatGPTEmailInPage() {
        if (location.origin !== 'https://chatgpt.com') return {known:false};
        try {
            const response = await fetch('https://chatgpt.com/api/auth/session', {
                method:'GET', credentials:'include', cache:'no-store',
                headers:{accept:'application/json'}
            });
            if (response.status === 401) return {known:true,email:null};
            if (!response.ok) return {known:false};
            const session = await response.json();
            if (!session || typeof session !== 'object' || Array.isArray(session)) return {known:false};
            const email = session.user?.email;
            if (typeof email === 'string' && email.length <= 320 && /^[^\s@]+@[^\s@]+$/.test(email))
                return {known:true,email};
            if (Object.keys(session).length === 0 || session.user === null) return {known:true,email:null};
            return {known:false};
        } catch { return {known:false}; }
    }

    function validEmail(value) {
        return typeof value === 'string' && value.length <= 320 && /^[^\s@]+@[^\s@]+$/.test(value);
    }

    async function refreshEmailLabels() {
        if (!enabled) return;
        const stores = Array.from(accountStores);
        const all = await tabs();
        // Query at most one eligible, currently loaded ChatGPT tab per store.
        const byStore = new Map();
        for (const tab of all) {
            const store = storeOf(tab);
            if (!accountStores.has(store) || !isChatGPTSiteTab(tab,store)) continue;
            if (new URL(tab.url).origin !== 'https://chatgpt.com') continue;
            if (!byStore.has(store) || tab.active) byStore.set(store,tab);
        }
        for (const store of stores) {
            const tab = byStore.get(store);
            if (!tab) continue;
            try {
                const injection = {target:{tabId:tab.id},func:readChatGPTEmailInPage};
                if (!firefox) injection.world = 'MAIN';
                const injected = await globalThis.CpoBrowserApi.inject(injection);
                const first = Array.isArray(injected) ? injected[0] : injected;
                const result = first && Object.prototype.hasOwnProperty.call(first,'result') ? first.result : first;
                const current = await invoke('tabGet',tab.id);
                if (!accountStores.has(store) || !isChatGPTSiteTab(current,store) || current.url !== tab.url) continue;
                if (!result?.known || (result.email !== null && !validEmail(result.email))) continue;
                // A confirmed sign-out clears the previous email. A network
                // failure does not erase a previously verified local label.
                const email = result.email;
                await invoke('localSet',{[emailKey(store)]:email});
                const option = Array.from(account.children).find(item=>item.value===store);
                if (option) {
                    option.text = email || option.getAttribute('data-fallback') || accountLabel(store);
                    option.title = email ? 'Verified ChatGPT account email' : 'Signed out';
                }
            } catch {}
        }
    }

    async function refreshAccounts() {
        const [stored, containers] = await Promise.all([
            invoke('localGet',[selectedAccountKey]),
            firefox ? invoke('containerQuery',{}).catch(()=>null) : []
        ]);
        const previous = account.value || navigation.get('account') || stored?.[selectedAccountKey];
        const names = new Map((containers || []).filter(container => isContainerStore(container.cookieStoreId))
            .map(container => [container.cookieStoreId, container.name]));
        const stores = new Set([defaultStore]);
        if (firefox) {
            for (const [store,name] of names) {
                if (typeof name === 'string' && /^ChatGPT Lite [1-9]\d*$/.test(name)) stores.add(store);
            }
            // Preserve an explicitly routed conversation's original container rather
            // than silently opening it under the default account. Never enumerate
            // unrelated Firefox containers in an ordinary Lite workspace.
            const routed = navigation.get('account');
            if (isContainerStore(routed) && (names.has(routed) || containers === null)) stores.add(routed);
            if (containers === null && isContainerStore(previous) && accountStores.has(previous)) stores.add(previous);
        }
        accountStores = stores;
        const emails = await invoke('localGet',Array.from(stores,emailKey));
        const options = Array.from(stores, store => {
            const name = names.get(store);
            const number = typeof name === 'string' ? /^ChatGPT Lite ([1-9]\d*)$/.exec(name)?.[1] : null;
            const fallback = number ? 'Account ' + number : accountLabel(store);
            const email = emails?.[emailKey(store)];
            const option = new Option(validEmail(email) ? email : fallback,store);
            option.setAttribute('data-fallback',fallback);
            option.title = validEmail(email) ? 'Last verified ChatGPT account email' : 'Log in to identify this account';
            return option;
        });
        account.replaceChildren(...options);
        account.value = stores.has(previous) ? previous : defaultStore;
        el('add-account').hidden = !firefox;
        el('account-help').textContent = !firefox ? 'Use a separate browser profile for another account.'
            : containers === null ? 'Firefox containers are unavailable. Check container permissions.'
            : 'Each added account has its own Firefox session.';
    }

    // Native ChatGPT feature pages use the selected browser session, never
    // another container's existing tab. Keep the full site available.
    async function openNativePage(path, label) {
        const store = account.value;
        if (!accountStores.has(store)) throw new Error('Select an available account first.');
        const existing = (await tabs()).find(tab => {
            if (!tab || tab.incognito || storeOf(tab)!==store) return false;
            try {
                const url = new URL(tab.url || '');
                return url.origin==='https://chatgpt.com' &&
                    url.pathname.replace(/\/$/,'')===path;
            } catch { return false; }
        });
        if (existing) await invoke('tabUpdate',existing.id,{active:true});
        else await createTab('https://chatgpt.com'+path,true,store);
        status('Opened ChatGPT '+label+' for the selected account.');
    }

    async function loginAccount() {
        const store = account.value;
        if (!accountStores.has(store)) throw new Error('Select an available account first.');
        // Establish the login-tab marker before navigating so an authentication
        // redirect that drops cpo-full-site cannot replace the tab with Lite.
        const tab = await invoke('tabCreate',firefox
            ? {url:'about:blank',active:true,cookieStoreId:store} : {url:'about:blank',active:true});
        if (!tab?.id || tab.incognito || storeOf(tab) !== store)
            throw new Error('Could not open the selected login session safely.');
        await invoke('localSet',{[loginTabKey(tab.id)]:{store,expires:Date.now()+30*60*1000}});
        await invoke('tabUpdate',tab.id,{url:'https://chatgpt.com/auth/login?cpo-full-site=1'});
        status('Log in on the ChatGPT tab, then return here. The account email updates automatically.');
    }

    async function switchAccount() {
        if (!accountStores.has(account.value)) throw new Error('Select an available account first.');
        await invoke('localSet',{[selectedAccountKey]:account.value});
        conversation.value = '';
        el('chat-search').value = '';
        visibleRows = [];
        pinnedIds = new Set();
        await importHistory(true);
    }

    async function addAccount() {
        if (!firefox) throw new Error('Use a separate browser profile for another account.');
        const containers = await invoke('containerQuery',{});
        const names = new Set(containers.map(container => container.name));
        let number = 1;
        while (names.has(containerPrefix + number)) number++;
        const created = await invoke('containerCreate',{
            name:containerPrefix + number, color:'blue', icon:'circle'
        });
        const store = created?.cookieStoreId;
        if (!isContainerStore(store)) throw new Error('Firefox did not return a valid new container.');
        await refreshAccounts();
        if (!accountStores.has(store)) throw new Error('The new container is unavailable. Reopen Lite and try again.');
        account.value = store;
        await switchAccount();
        await loginAccount();
    }

    async function render() {
        const store = account.value;
        const previous = conversation.value;
        const [saved, pins] = await Promise.all([rowsFor(store), invoke('localGet',[pinKey(store)])]);
        const routed = requestedChat && store === (navigation.get('account') || defaultStore)
            ? conversationUrl(requestedChat) : null;
        if(routed && !saved.some(row=>row.url===routed.url))saved.unshift({url:routed.url,title:'Conversation from this link'});

        if (account.value !== store) return;
        visibleRows = saved.filter(row => conversationUrl(row?.url)).map(row => ({url:row.url,title:String(row.title || 'Untitled chat')}));
        pinnedIds = new Set(Array.isArray(pins?.[pinKey(store)]) ? pins[pinKey(store)] : []);
        conversation.replaceChildren(...visibleRows.map(row => new Option(row.title, row.url)));
        if (visibleRows.some(row => row.url === previous)) conversation.value = previous;
        else if(routed) conversation.value = routed.url;
        else conversation.value = '';
        renderSidebar();
        await renderJobs();
        await renderUsage();
    }

    async function renderJobs() {
        const store = account.value;
        const [all, result] = await Promise.all([tabs(), send({action:'getRunningJobs'})]);
        if (account.value !== store) return;
        const byId = new Map(all.filter(tab => !tab.incognito && storeOf(tab) === store).map(tab => [String(tab.id), tab]));
        const jobs = el('jobs');
        jobs.replaceChildren();
        for (const [id, job] of Object.entries(result?.jobs || {})) {
            const tab = byId.get(id);
            if (!conversationUrl(tab?.url)) continue;
            const row = document.createElement('p');
            const label = engine.popupStatus(job) || job.status || 'Queued';
            row.append(document.createTextNode((tab.title || 'ChatGPT') + ' · ' + label + ' '));
            for (const [name, action] of [['Retry','retryPausedJob'],['Stop','stopSequence']]) {
                if (name === 'Retry' && !job.isPaused && job.status !== 'paused') continue;
                const button = document.createElement('button');
                button.type = 'button';
                button.textContent = name;
                button.onclick = () => run(async () => {
                    const liveTab = await invoke('tabGet', Number(id));
                    if (!liveTab || liveTab.incognito || storeOf(liveTab) !== account.value) {
                        throw new Error('The queue tab changed accounts.');
                    }
                    const reply = await send({action,tabId:Number(id)});
                    if (!reply?.ok) throw new Error(reply?.error || 'Could not update queue.');
                    await render();
                });
                row.append(button);
            }
            jobs.append(row);
        }
    }

    function isChatGPTSiteTab(tab, store) {
        if (!tab || tab.incognito || tab.discarded || tab.status !== 'complete' || storeOf(tab) !== store) return false;
        try {
            const url = new URL(tab.url || '');
            return url.protocol === 'https:' && !url.port && engine.providerHost(url.hostname) === 1;
        } catch { return false; }
    }

    async function readChatGPTUsageInPage() {
        try {
            const usageUrl = new URL('/backend-api/wham/usage', location.origin).href;
            const requestOptions = {
                method: 'GET',
                credentials: 'include',
                cache: 'no-store',
                headers: { accept: 'application/json' }
            };
            let response = await fetch(usageUrl, requestOptions);
            if (response.status === 401 || response.status === 403) {
                // Keep the short-lived session token inside the page context.
                // Only parsed quota fields are returned to the extension.
                const sessionResponse = await fetch(new URL('/api/auth/session', location.origin).href, {
                    method: 'GET',
                    credentials: 'include',
                    cache: 'no-store',
                    headers: { accept: 'application/json' }
                });
                if (sessionResponse.ok) {
                    const session = await sessionResponse.json();
                    const accessToken = session?.accessToken ?? session?.access_token ?? session?.tokens?.access_token ?? null;
                    const accountId = session?.account?.id ?? session?.account_id ?? session?.accountId ?? null;
                    if (accessToken) {
                        const headers = { accept: 'application/json', authorization: 'Bearer ' + accessToken };
                        if (accountId) headers['ChatGPT-Account-Id'] = String(accountId);
                        response = await fetch(usageUrl, {
                            method: 'GET',
                            credentials: 'include',
                            cache: 'no-store',
                            headers
                        });
                    }
                }
            }
            if (!response.ok) return { ok: false, status: response.status };
            const data = await response.json();
            const rateSource = data?.rate_limit ?? data?.rate_limits ?? data?.rateLimit ?? {};
            const rate = Array.isArray(rateSource) ? (rateSource[0]?.rate_limit ?? rateSource[0] ?? {}) : rateSource;
            const project = window => {
                if (!window || typeof window !== 'object') return null;
                const used = window.used_percent ?? window.usedPercent ?? window.used_percentage ?? window.usage_percent ?? null;
                const left = window.percent_left ?? null;
                return {
                    usedPercent: used ?? (left == null ? null : 100 - Number(left)),
                    resetAt: window.reset_at ?? window.resetAt ?? window.reset_time_ms ?? window.resetsAt ?? null,
                    resetAfterSeconds: window.reset_after_seconds ?? window.resetAfterSeconds ?? null,
                    windowSeconds: window.limit_window_seconds ?? window.window_seconds ?? window.duration_seconds ??
                        window.windowDurationSeconds ?? (window.window_duration_mins == null ? null : Number(window.window_duration_mins) * 60),
                    used: window.used ?? null,
                    limit: window.limit ?? null
                };
            };
            return {
                ok: true,
                planType: data?.plan_type ?? data?.plan?.type ?? null,
                messageCap: rate.message_cap ?? data?.message_cap ?? null,
                primary: project(rate.five_hour ?? rate.primary_window ?? rate.primary),
                secondary: project(rate.weekly ?? rate.secondary_window ?? rate.secondary)
            };
        } catch (error) {
            return { ok: false, error: String(error?.message || error) };
        }
    }

    function usageResetTimestamp(window) {
        if (window?.resetAt != null) {
            const raw = window.resetAt;
            if (typeof raw === 'string' && !/^\d+(?:\.\d+)?$/.test(raw)) {
                const parsed = Date.parse(raw);
                if (Number.isFinite(parsed)) return parsed;
            }
            const numeric = Number(raw);
            if (Number.isFinite(numeric)) return numeric < 1000000000000 ? numeric * 1000 : numeric;
        }
        if (window?.resetAfterSeconds != null) {
            const seconds = Number(window.resetAfterSeconds);
            if (Number.isFinite(seconds)) return Date.now() + Math.max(0, seconds) * 1000;
        }
        return null;
    }

    function normalizeUsageWindow(raw, fallbackLabel) {
        if (!raw || typeof raw !== 'object') return null;
        let usedPercent = raw.usedPercent == null ? null : Number(raw.usedPercent);
        if (!Number.isFinite(usedPercent)) {
            const used = Number(raw.used);
            const limit = Number(raw.limit);
            usedPercent = Number.isFinite(used) && Number.isFinite(limit) && limit > 0
                ? used / limit * 100 : null;
        }
        if (usedPercent != null && Number.isFinite(usedPercent)) {
            usedPercent = Math.max(0, Math.min(100, usedPercent));
        } else {
            usedPercent = null;
        }
        const duration = raw.windowSeconds == null ? null : Number(raw.windowSeconds);
        const label = Number.isFinite(duration) && duration >= 172800
            ? 'Weekly window'
            : Number.isFinite(duration) && duration > 0
                ? Math.max(1, Math.round(duration / 3600)) + '-hour window'
                : fallbackLabel;
        return { label, usedPercent, resetAt: usageResetTimestamp(raw), windowSeconds: Number.isFinite(duration) ? duration : null };
    }

    function formatUsageDuration(milliseconds) {
        const seconds = Math.max(0, Math.ceil(milliseconds / 1000));
        const days = Math.floor(seconds / 86400);
        const hours = Math.floor((seconds % 86400) / 3600);
        const minutes = Math.floor((seconds % 3600) / 60);
        return [days ? days + 'd' : '', hours ? hours + 'h' : '', minutes + 'm']
            .filter(Boolean).join(' ');
    }

    function updateUsageCountdowns() {
        for (const node of el('usage-windows').querySelectorAll('[data-reset-at]')) {
            const resetAt = Number(node.getAttribute('data-reset-at'));
            if (!Number.isFinite(resetAt)) continue;
            const remaining = resetAt - Date.now();
            const countdown = remaining <= 0 ? 'Reset time reached' : 'Resets in ' + formatUsageDuration(remaining);
            node.textContent = countdown + ' · ' + new Date(resetAt).toLocaleString();
        }
    }

    function createUsageCard(label, window) {
        const card = document.createElement('article');
        card.className = 'usage-card';
        const heading = document.createElement('h3');
        heading.textContent = window?.label || label;
        card.appendChild(heading);
        if (!window) {
            const unavailable = document.createElement('p');
            unavailable.className = 'usage-muted';
            unavailable.textContent = 'This window was not returned by ChatGPT for this session.';
            card.appendChild(unavailable);
            return card;
        }
        if (window.usedPercent != null) {
            const progress = document.createElement('progress');
            progress.max = 100;
            progress.value = window.usedPercent;
            card.appendChild(progress);
            const usage = document.createElement('p');
            usage.textContent = window.usedPercent.toFixed(1) + '% used · ' + (100 - window.usedPercent).toFixed(1) + '% remaining';
            card.appendChild(usage);
        } else {
            const unavailable = document.createElement('p');
            unavailable.className = 'usage-muted';
            unavailable.textContent = 'Usage percentage unavailable.';
            card.appendChild(unavailable);
        }
        const reset = document.createElement('p');
        reset.className = 'usage-muted';
        if (window.resetAt != null) {
            reset.setAttribute('data-reset-at', String(window.resetAt));
            reset.textContent = 'Calculating reset time…';
        } else {
            reset.textContent = 'Reset timestamp unavailable.';
        }
        card.appendChild(reset);
        return card;
    }

    async function renderUsage() {
        const store = account.value;
        const host = el('usage-windows');
        const info = el('usage-status');
        host.replaceChildren();
        if (usageTimer) clearInterval(usageTimer);
        usageTimer = null;
        if (!enabled) {
            info.textContent = 'Enable the extension to load account usage.';
            return;
        }
        try {
            const all = await tabs();
            if (account.value !== store) return;
            const candidates = all.filter(tab => isChatGPTSiteTab(tab, store));
            const tab = candidates.find(candidate => candidate.active) || candidates[0];
            if (!tab) {
                info.textContent = 'Open ChatGPT in this account, then refresh usage. Lite cannot read another Firefox container’s session.';
                return;
            }
            info.textContent = 'Reading usage from ' + (tab.title || 'ChatGPT') + '…';
            const injection = {
                target: { tabId: tab.id },
                func: readChatGPTUsageInPage
            };
            if (!firefox) injection.world = 'MAIN';
            const injected = await globalThis.CpoBrowserApi.inject(injection);
            if (account.value !== store) return;
            const first = Array.isArray(injected) ? injected[0] : injected;
            const result = first && typeof first === 'object' &&
                Object.prototype.hasOwnProperty.call(first, 'result') ? first.result : first;
            if (!result?.ok) {
                info.textContent = result?.status
                    ? 'ChatGPT usage request returned HTTP ' + result.status + '. Confirm that this account is signed in.'
                    : 'Could not read ChatGPT usage: ' + (result?.error || 'the usage endpoint was unavailable.');
                return;
            }
            const current = await invoke('tabGet', tab.id);
            if (account.value !== store) return;
            if (!current || current.incognito || storeOf(current) !== store || current.url !== tab.url) {
                info.textContent = 'The ChatGPT tab changed while usage was loading. Refresh and try again.';
                return;
            }
            const usageWindows = [
                normalizeUsageWindow(result.primary, '5-hour window'),
                normalizeUsageWindow(result.secondary, 'Weekly window')
            ].filter(Boolean);
            const fiveHour = usageWindows.find(window => window.windowSeconds != null
                ? window.windowSeconds < 172800 : window.label !== 'Weekly window') || null;
            const weekly = usageWindows.find(window => window.windowSeconds != null
                ? window.windowSeconds >= 172800 : window.label === 'Weekly window') || null;
            host.appendChild(createUsageCard('5-hour window', fiveHour));
            host.appendChild(createUsageCard('Weekly window', weekly));
            const details = [];
            if (result.planType) details.push('Plan: ' + result.planType);
            const cap = Number(result.messageCap);
            if (result.messageCap != null && Number.isFinite(cap)) details.push('Message cap: ' + cap);
            details.push('Updated ' + new Date().toLocaleTimeString());
            info.textContent = details.join(' · ');
            updateUsageCountdowns();
            usageTimer = setInterval(updateUsageCountdowns, 1000);
        } catch (error) {
            info.textContent = 'Could not load usage: ' + (error?.message || error);
        }
    }

    // Run only on an explicitly selected ChatGPT tab. Read navigation links
    // and their labels without collecting message bodies or session cookies.
    function readSidebar(maximum, titleLimit) {
        const rows = [];
        for (const link of document.querySelectorAll('nav a[href], aside a[href]')) {
            if (!link.pathname.includes('/c/')) continue;
            const title = (link.textContent || '').trim().slice(0, titleLimit);
            if (title) rows.push({url:link.href,title});
            if (rows.length >= maximum) break;
        }
        return rows;
    }

    async function importHistory(silent = false) {
        await refreshAccounts();
        await refreshEmailLabels();
        const store = account.value;
        const max = engine.call('cpo_lite_limit',[0]);
        const titleLimit = engine.call('cpo_lite_limit',[2]);
        const found = new Map();
        function add(row) {
            const chat = conversationUrl(row.url);
            if (chat && !found.has(chat.id) && found.size < max) {
                found.set(chat.id, {url:chat.url,title:String(row.title || chat.id).slice(0,titleLimit)});
            }
        }
        let inspected = false;
        for (const tab of await tabs()) {
            if (tab.incognito || storeOf(tab) !== store) continue;
            add(tab);
            if (inspected || tab.discarded || tab.status !== 'complete') continue;
            let url;
            try { url = new URL(tab.url); } catch { continue; }
            if (url.origin !== 'https://chatgpt.com') continue;
            try {
                const result = await globalThis.CpoBrowserApi.inject({target:{tabId:tab.id},func:readSidebar,args:[max,titleLimit]});
                const current = await invoke('tabGet', tab.id);
                if (current?.url !== tab.url || storeOf(current) !== store || current.incognito) continue;
                for (const row of result?.[0]?.result || result?.[0] || []) add(row);
                inspected = true;
            } catch {}
        }
        const imported = found.size;
        for (const row of await rowsFor(store)) add(row);
        const keys = (await invoke('localGet', [accountKey]))?.[accountKey] || [];
        await invoke('localSet', {
            [accountKey]:Array.from(new Set([...keys,store])),
            [namespace + store]:Array.from(found.values())
        });
        await render();
        if (!silent) status(imported ? 'Saved ' + found.size + ' conversation links.' : 'Open ChatGPT in this account, then refresh to import its visible history.');
    }

    async function openConversation(active) {
        const chat = selectedChat();
        const store = account.value;
        const all = await tabs();
        const candidates = all.filter(tab => target(tab,store,chat));
        const running = !active && candidates.length ? (await send({action:'getRunningJobs'}))?.jobs : null;
        const existingQueue = candidates.find(tab => running?.[tab.id]);
        const matching = existingQueue || candidates.find(tab => !tab.discarded) || candidates[0];
        if (matching) {
            if (active) await invoke('tabUpdate', matching.id, {active:true});
            else if (matching.discarded) {
                try {
                    await invoke('tabReload', matching.id);
                    const reloaded = await invoke('tabGet', matching.id);
                    if (!reloaded.discarded || existingQueue) return reloaded;
                } catch (error) {
                    if (existingQueue) throw error;
                }
                return createTab(chat.url,false,store);
            }
            return matching;
        }
        return createTab(chat.url,active,store);
    }

    async function enqueue() {
        const store = account.value;
        const chat = selectedChat();
        const input = el('prompts');
        const messages = input.value.split(/^---[ \t]*$/m).map(text => text.trim()).filter(Boolean);
        const limit = engine.call('cpo_lite_limit',[1]);
        if (!messages.length || messages.length > limit) throw new Error('Enter between 1 and ' + limit + ' prompts.');
        const tab = await openConversation(false);
        const id = tab?.id;
        if (!id || tab.incognito || storeOf(tab) !== store) throw new Error('Could not open the selected account safely.');
        let identity = null;
        for (let attempt = 0; attempt < 40; attempt++) {
            const current = await invoke('tabGet', id);
            if (storeOf(current) !== store || current.incognito) break;
            if (target(current,store,chat) && current.status === 'complete') {
                const reply = await invoke('tabSend',id,{type:'GET_CONVERSATION_IDENTITY'}).catch(()=>null);
                if (target(current,store,chat,reply?.identity || {})) {
                    identity = reply.identity;
                    break;
                }
            }
            await new Promise(resolve => setTimeout(resolve,250));
        }
        if (!identity) throw new Error('Could not verify the conversation in this account. Open it and check that you are signed in.');
        const current = await invoke('tabGet', id);
        if (!target(current,store,chat,identity)) throw new Error('The queue target changed.');
        await invoke('localSet',{[markerKey(id)]:{store, url:current.url, key:chat.key}});
        const request = {tabId:id,conversationIdentity:identity,waitForIdleBeforeStart:true};
        const result = await send(messages.length === 1
            ? {...request, action:'enqueueMessage', message:messages[0], position:'end'}
            : {...request, action:'startSequence', messages});
        if (!result?.ok) throw new Error(result?.error || 'Could not queue the prompts.');
        input.value = '';
        status('Queued ' + messages.length + (messages.length === 1 ? ' prompt.' : ' prompts.'));
        await render();
    }

    async function unload() {
        const store = account.value;
        let count = 0;
        for (const tab of await tabs()) {
            const chat = conversationUrl(tab.url);
            if (!chat || !target(tab,store,chat) || tab.active || tab.discarded) continue;
            const result = await send({action:'discardHistorySource',tabId:tab.id,expectedUrl:tab.url,expectedIdentity:chat.key});
            if (result?.ok) count++;
        }
        status(count ? 'Unloaded ' + count + ' idle conversation tab(s).' : 'No idle conversation tabs were eligible to unload.');
    }

    function applyPreference(value) {
        enabled = engine.extensionAllowed(value);
        workspace.disabled = !enabled || busy;
        if (!enabled) {
            status('Extension off. Turn it on from the extension popup.');
            if (usageTimer) clearInterval(usageTimer);
            usageTimer = null;
        }
    }

    async function run(effect) {
        if (busy || !enabled) return;
        busy = true;
        workspace.disabled = true;
        status('');
        try { await effect(); }
        catch (error) { status(error?.message || 'Could not complete the action.'); }
        finally {
            busy = false;
            workspace.disabled = !enabled;
        }
    }

    async function initialize() {
        status('Loading ChatGPT Lite…');
        if (!engine || !globalThis.CpoBrowserApi) throw new Error('Required extension scripts unavailable. Reinstall or reload the extension.');
        if (!await engine.load()) throw new Error('Required Rust queue engine unavailable.');
        const preference = await engine.readExtensionPreference();
        await refreshAccounts();
        applyPreference(preference);
        workspace.disabled = true;
        if (enabled) await importHistory(true);
        else await render();
        workspace.disabled = !enabled;
        if (enabled) status('');
        el('home').onclick = () => run(async () => { await createTab('https://chatgpt.com/',true,account.value); status('Opened ChatGPT. Refresh usage after the page loads.'); });
        el('refresh').onclick = () => run(importHistory);
        el('scheduled-tasks').onclick = () => run(() => openNativePage('/schedules','Scheduled tasks'));
        el('dots').onclick = () => run(() => openNativePage('/dots','Dots'));
        el('chat-search').oninput = renderSidebar;
        el('pin').onclick = () => run(togglePin);
        el('open').onclick = () => run(async () => { await openConversation(true); await renderUsage(); });
        el('unload').onclick = () => run(unload);
        el('usage-refresh').onclick = () => run(async () => { await refreshEmailLabels(); await renderUsage(); });
        window.addEventListener?.('focus', () => run(refreshEmailLabels));
        el('add-account').onclick = () => run(addAccount);
        el('login-account').onclick = () => run(loginAccount);
        account.onchange = () => run(switchAccount);
        el('queue').onsubmit = event => { event.preventDefault(); run(enqueue); };
        chrome.storage.onChanged.addListener((changes, area) => {
            if (area === 'sync' && changes[engine.extensionKey]) {
                applyPreference(changes[engine.extensionKey].newValue);
                if (enabled) status('');
            }
            if (area === 'local' && changes.runningJobs && !busy && enabled) renderJobs().catch(()=>{});
        });
    }
    initialize().catch(error => status(error?.message || 'Could not open ChatGPT Lite.'));
})();
"####;
