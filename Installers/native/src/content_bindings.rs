//! Generate the content script's browser-effect adapter. Lifecycle,
//! submission, route, mutation, history and observer policy is Rust-owned.
use super::Result;
use std::{fs,path::Path};
pub const OUTPUT:&str="content.js";
pub fn generate(stage:&Path)->Result<()>{
    fs::write(stage.join(OUTPUT),String::from("// @generated Rust content controller host. DO NOT EDIT.\n")+HOST)?;
    println!("Generated {OUTPUT} from Rust content controller");
    Ok(())
}
const HOST:&str=r####"(() => {
  'use strict';

  let cpoHistoryPatched = false;
  const facts=(...values)=>values.reduce((flags,value,index)=>flags|(Number(!!value)<<index),0);

  class ChatGPTOptimizer {
    constructor() {
      this.config = {
        enabled: true,
        windowSize: 50,
        batchSize: 25,
        autoScroll: true,
        offscreenRendering: false,
        adaptiveBudget: false,
        resourceBudget: 8000,
        evictPausedMedia: false
      };

      this.state = {
        container: null,
        moreBanner: null,
        hiddenCount: 0,
        visibleCount: 0,
        manualVisibleCount: 0,
        adaptiveTarget: 0,
        observer: null,
        mutationObserver: null,
        isInitialized: false,
        lastMessageCount: 0,
        enterQueueListenerAttached: false,
        submissionObserverAttached: false,
        inlineQueueInFlight: false,
        pendingQueueBubbles: [],
        pendingQueueObserver: null,
        lastQueuedAt: 0,
        lastQueuedText: '',
        enterDiagnostics: [],
        routeKey: null,
        routeWatcherAttached: false,
        optimizerBound: false,
        rootObserver: null,
        perf: { scans: 0, lastScanMs: 0, lastWindowMs: 0, mutationSkips: 0, mutationRefreshes: 0 }
      };

      this._cachedMessages = null;
      this._cacheTimestamp = null;
      this._messageCacheTimer = null;
      /** @type {WeakMap<Element, Record<string, string>>} */
      this.mediaOriginals = new WeakMap();
      this.mediaJournal = new Set();
      this.mediaJournalKeys = new WeakMap();
      this.mediaJournalFinalizer = typeof FinalizationRegistry==='function' ? new FinalizationRegistry(ref=>this.mediaJournal.delete(ref)) : null;
      this.mediaStats = { imagesEvicted: 0, playbackEvicted: 0, restored: 0, estimatedImageBytes: 0 };
      this._loggedSelector = null;
      this._lastNoMessageLog = 0;
      this.refreshTimeout = null;
      /** @type {Record<string, (...args: number[]) => number> | null} */
      this.nativeCore = null;
      this.nativeCoreState = 'not loaded';
      this.browserEngine = null;
      this.browserEngineReady = null;
      this.nativeMemoryBytes = 0;
      /** @type {ReturnType<ChatGPTOptimizer['sampleResources']> | null} */
      this.resourceSample = null;
      /** @type {Promise<boolean> | null} */
      this.nativeCoreLoading = null;

      this.provider = null;
      this.extensionActive = false;

      this.initialization=this.init();
    }

    resolveProvider() {
      let registry = typeof globalThis !== 'undefined' ? globalThis.ProviderAdapterRegistry : null;
      if (!registry && typeof require === 'function') {
        try {
          registry = require('./rust-browser-bridge.js');
        } catch {}
      }

      const currentUrl = typeof location !== 'undefined' ? location.href : (typeof window !== 'undefined' ? window.location?.href : '');
      if (typeof getProviderForUrl === 'function') {
        const found = getProviderForUrl(currentUrl);
        if (found) return found;
      }
      if (registry && typeof registry.getProviderForUrl === 'function') {
        const found = registry.getProviderForUrl(currentUrl);
        if (found) return found;
      }
      return null;
    }

    async init() {
      const engine=globalThis.CpoQueueEngine;
      if(await engine?.load()){
        this.provider=this.resolveProvider();
        await this.loadConfig();
        let changed=false;
        globalThis.chrome?.storage?.onChanged?.addListener((changes,area)=>{
          if(area==='sync'&&changes[engine.extensionKey]){
            changed=true;
            this.applyExtensionPreference(changes[engine.extensionKey].newValue);
          }
        });
        try {
          const value=await engine.readExtensionPreference();
          if(!changed){
            if(engine.extensionAllowed(value)&&await this.redirectToLite(engine))return;
            await this.applyExtensionPreference(value);
          }
        } catch (error) {
          console.warn('CPO: Could not read extension setting.',error);
        }
      }

      if (typeof chrome !== 'undefined' && chrome.runtime?.onMessage) {
        globalThis.CpoBrowserApi.listen(async(message,sender,sendResponse)=>{
          const queue=globalThis.CpoQueueEngine;
          const queueReady=await queue?.load();
          const code=queueReady?queue.eventCode(0,message?.type):0;
          if(!code){
            // The only operation permitted without native routing is to
            // reveal content and report that the engine is unavailable.
            if(this.extensionActive&&message?.type==='TOGGLE_OPTIMIZER'&&this.config.enabled){
              this.config.enabled=false;this.unbindOptimizer();this.saveConfig();
              sendResponse({success:true,enabled:false});return;
            }
            sendResponse({ok:false,safe:false,error:'Required Rust event router unavailable or unknown message.'});return;
          }
          if(!queue.extensionAllowed(!this.extensionActive,2,code)){
            sendResponse({ok:false,safe:false,error:'The extension is turned off.'});
            return;
          }
          const kind=queue.call('cpo_content_event_kind',[code]);
          if(kind==null){sendResponse({ok:false,safe:false,error:'Native event classification failed.'});return;}
          if(kind){
            const browserReady=await this.loadRustBrowserEngine();
            if(!browserReady||this.browserEngine?.eventReady(kind,queueReady)!==true){
              sendResponse({ok:false,safe:false,error:'Required Rust browser event engine unavailable.'});
              return;
            }
          }
          this.handleMessage(message,sender,sendResponse,code);

        });
      }
    }

    async redirectToLite(engine) {
      const url=typeof location==='undefined'?null:new URL(location.href);
      const provider=url?.protocol==='https:'?engine.providerHost(url.hostname):0;
      const route=provider===1?engine.providerRoute(1,url.pathname):null;
      const flags=facts(route?.type==='new'||route?.type==='existing',window.top===window,
        url?.searchParams.get('cpo-full-site')==='1');
      if(engine.call('cpo_lite_redirect',[flags])!==1)return false;
      return (await globalThis.CpoBrowserApi.invoke('runtimeSend',{action:'openLiteForNavigation'}).catch(()=>null))?.redirected===true;
    }

    async applyExtensionPreference(value) {
      const enabled=globalThis.CpoQueueEngine?.extensionAllowed(value)===true;
      if(enabled===this.extensionActive)return;
      this.extensionActive=enabled;
      if(!enabled){
        this.state.rootObserver?.disconnect();
        this.state.rootObserver=null;
        this.unbindOptimizer();
        return;
      }

      if(!await this.loadRustBrowserEngine()||!this.extensionActive)return;
      const start=()=>{
        if(this.extensionActive)this.bootstrapReady=Promise.resolve(this.bootstrap());
      };
      if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',start,{once:true});
      else start();
    }

    async loadConfig() {
      try {
        const stored = await storageSyncGet(this.config);
        this.config = { ...this.config, ...stored };
        // Normalize loaded values once native policy becomes available.
        await globalThis.CpoQueueEngine?.load();
        Object.assign(this.config,globalThis.CpoQueueEngine?.settings(this.config)??{});
      } catch (error) {
        console.warn('CPO: Could not load config, using defaults', error);
      }
    }

    async saveConfig() {
      try {
        await storageSyncSet(this.config);
      } catch (error) {
        console.warn('CPO: Could not save config', error);
      }
    }

    /**
     * @param {ContentScriptMessage} message
     * @param {chrome.runtime.MessageSender} sender
     * @param {(response?: ContentScriptResponse) => void} sendResponse
     */
    handleMessage(message, sender, sendResponse, code = globalThis.CpoQueueEngine?.eventCode(0,message?.type)) {
      switch (code) {
        case 1:
          Promise.resolve(this.loadRustBrowserEngine()).then(ready =>
            sendResponse({ ok: !!ready && !!this.provider && !!this.browserEngine?.exports, nativeSubmission: !!ready && !!this.provider && !!this.browserEngine?.exports }),
            () => sendResponse({ ok: false, nativeSubmission: false }));
          break;

        case 2:
          this.performNativeSubmission(message).then(sendResponse, () =>
            sendResponse({ ok: false, error: 'Native submission failed.', details: { failureClass: 'submission-unconfirmed' } }));
          break;

        case 3:
          if (!this.provider?.supportsOptimizer) {
            sendResponse({ success: false, enabled: false, unsupported: true, provider: this.provider?.id || null });
            break;
          }
          this.toggle();
          sendResponse({ success: true, enabled: this.config.enabled });
          break;

        case 4: {
          if (['windowSize', 'adaptiveBudget', 'resourceBudget'].some(key =>
              Object.prototype.hasOwnProperty.call(message.config || {}, key) &&
              message.config[key] !== this.config[key])) {
            this.state.visibleCount = 0;
            this.state.manualVisibleCount = 0;
            this.resourceSample = null;
          }
          const mediaChanged = Object.prototype.hasOwnProperty.call(message.config || {}, 'evictPausedMedia') &&
            message.config.evictPausedMedia !== this.config.evictPausedMedia;
          this.config = { ...this.config, ...message.config };
          Object.assign(this.config,globalThis.CpoQueueEngine?.settings(this.config)??{});
          if (mediaChanged && this.state.container) {
            for (const message of this.state.container.querySelectorAll('.cpo-hidden')) {
              if (this.config.evictPausedMedia) this.evictPlayback(message);
              else this.restorePlayback(message);
            }
          }
          this.saveConfig();

          if (this.config.enabled) {
            this.refresh();
          }

          sendResponse({ success: true, enabled: this.config.enabled });
          break;
        }

        case 5:
          try { sendResponse(this.captureHistoryBatch(message)); }
          catch { sendResponse({ ok: false, error: 'History capture failed.' }); }
          break;

        case 6:
          sendResponse({ safe: this.canDiscardInactiveTab() });
          break;

        case 7: {
          const messages = this.getMessageNodes();

          sendResponse({
            enabled: this.config.enabled,
            messageCount: messages.length,
            hiddenCount: this.state.hiddenCount,
            visibleCount: this.state.visibleCount,
            debugInfo: {
              containerFound: !!this.state.container,
              bannerExists: !!this.state.moreBanner,
              initialized: this.state.isInitialized,
              selector: this._loggedSelector || 'none',
              compatibility: this.getCompatibilityDiagnostics(),
              enterDiagnostics: this.state.enterDiagnostics || [],
              browserEngine: this.browserEngine?.status || 'not loaded',
              optimizerEngine: this.nativeCoreState === 'Rust/WASM' ? 'Rust/WASM' : 'Unavailable (' + (this.nativeCoreState || 'not loaded') + ')',
              resources: this.getResourceDiagnostics(messages),
              performance: { ...this.state.perf,
                browserObservation: this.provider?.getBrowserObservationDiagnostics?.() ?? null }
            }
          });

          break;
        }

        case 8: {
          const locationOrUrl = typeof window !== 'undefined' ? window.location : (typeof location !== 'undefined' ? location : '');
          const identity = this.provider && typeof this.provider.getConversationIdentity === 'function'
            ? this.provider.getConversationIdentity(locationOrUrl)
            : { provider: 'chatgpt', type: 'unknown', conversationId: null, key: 'chatgpt:unknown' };
          sendResponse({ ok: true, identity });
          break;
        }

        case 9: {
          if (this.provider && typeof this.provider.getBrowserObservationSnapshot === 'function') {
            const observation = this.provider.getBrowserObservationSnapshot(document, message.commandBinding || {});
            if (observation) {
              const token=message.observationWakeToken;
              const armed=typeof token==='string'&&token.length>0&&token.length<=128&&
                this.provider.armBrowserObservationWake?.(()=>{
                  if(!this.extensionActive)return;
                  globalThis.CpoBrowserApi.invoke('runtimeSend',{action:'browserObservationChanged',observationWakeToken:token}).catch(()=>{});
                })===true;
              sendResponse({ state: observation.generation, responseState: observation.responseState, observation,
                ...(armed?{observationWakeArmed:true}:{}) });
              break;
            }
          }
          const state = this.getGenerationState();
          let responseState = null;
          if (this.provider && typeof this.provider.getCommandResponseState === 'function') {
            responseState = this.provider.getCommandResponseState(document, message.commandBinding || {}, state);
          }
          sendResponse({ state, responseState });
          break;
        }

        case 10: {
          if (this.provider && typeof this.provider.getCommandTurnSnapshot === 'function') {
            const snapshot = this.provider.getCommandTurnSnapshot(document, {
              expectedText: message.expectedText,
              expectedFingerprint: message.expectedFingerprint
            });
            sendResponse({ ok: true, snapshot });
            break;
          }
          sendResponse({ ok: false, error: 'Turn snapshot is unavailable.' });
          break;
        }

        case 11: {
          if (this.provider && typeof this.provider.getBrowserObservationSnapshot === 'function') {
            const observation = this.provider.getBrowserObservationSnapshot(document, message.commandBinding || {});
            if (observation) {
              sendResponse({ ok: true, responseState: observation.responseState, observation });
              break;
            }
          }
          if (this.provider && typeof this.provider.getCommandResponseState === 'function') {
            const responseState = this.provider.getCommandResponseState(document, message.commandBinding || {});
            sendResponse({ ok: true, responseState });
            break;
          }
          sendResponse({ ok: false, error: 'Command response state is unavailable.' });
          break;
        }

        case 12: {
          const state = this.getGenerationState();
          const lastAssistant = this.provider && typeof this.provider.getLastAssistantTurn === 'function'
            ? this.provider.getLastAssistantTurn(document)
            : null;
          sendResponse({ ok: true, state, lastAssistant });
          break;
        }

        case 13: {
          const clicked = this.provider && typeof this.provider.clickRetryButton === 'function'
            ? this.provider.clickRetryButton(document)
            : false;
          sendResponse({ ok: clicked });
          break;
        }

        case 14: {
          sendResponse({ ok: true });
          setTimeout(() => {
            try {
              if (typeof window !== 'undefined' && window.location) {
                window.location.reload();
              }
            } catch (err) {
              console.warn('CPO: Failed to reload page', err);
            }
          }, 50);
          break;
        }

        case 15: {
          sendResponse({
            diagnostics: this.state.enterDiagnostics || []
          });
          break;
        }

        case 16: {
          const debugMessages = this.getMessageNodes();
          const compatibility = this.getCompatibilityDiagnostics();

          if (this.config.debug) {
            console.log('CPO Debug: Found messages:', debugMessages.length);
            console.log('CPO Debug compatibility:', compatibility);
            debugMessages.slice(0, 10).forEach((msg, i) => {
              console.log(`CPO Debug Message ${i + 1}:`, {
                tagName: msg.tagName || '',
                id: msg.id || '',
                testId: msg.getAttribute?.('data-testid') || '',
                role: msg.getAttribute?.('data-message-author-role') || ''
              });
            });
          }

          sendResponse({ count: debugMessages.length, diagnostics: compatibility });
          break;
        }

        default:
          sendResponse({ error: 'Unknown message type' });
      }
    }

    bootstrap() {
      if(!this.extensionActive||!this.provider||!this.browserEngine?.exports)return;
      this.setupComposerQueueShortcut();
      this.setupRouteWatcher();

      if (!this.provider?.supportsOptimizer) {
        this.state.isInitialized = true;
        console.log(`CPO: Queue shortcut ready on ${this.provider?.name || 'unsupported provider'}; optimizer unsupported.`);
        return;
      }

      const surface = this.getCurrentSurface();
      this.state.routeKey = surface.key;
      if (!surface.optimizerEligible) {
        this.state.isInitialized = true;
        console.log('CPO: Optimizer idle on unsupported ChatGPT route.');
        return;
      }

      return this.waitForMessages().then(async () => {
        await this.bindOptimizer();
        this.state.isInitialized = true;
        console.log('CPO: Initialized successfully');
      });
    }

    // Explicit snapshot requests only. No HTML, attachments, source attributes,
    // or React state are serialized; visible message text may be sensitive.
    captureHistoryBatch(request) {
      if (this.browserEngine?.contentGuard(4,facts(this.provider?.supportsOptimizer,this.canDiscardInactiveTab()))!==true) {
        return { ok: false, error: 'Chat must be inactive, idle and free of drafts or uploads.' };
      }
      const surface = this.getCurrentSurface();
      if (this.browserEngine?.contentGuard(5,facts(surface.conversationId,surface.optimizerEligible))!==true) {
        return { ok: false, error: 'Open a saved ChatGPT conversation first.' };
      }
      const messages = this.getMessageNodes();
      const total = messages.length;
      const offset = Number(request.offset || 0);
      if (!Number.isSafeInteger(offset)||offset<0||offset>0xffffffff||this.browserEngine?.contentHistoryOffset(offset,total)!==true) return { ok: false, error: 'Invalid history offset.' };
      // A route or count change aborts the snapshot rather than mixing chats.
      const identity = surface.key;
      if (typeof identity !== 'string' || !identity) return { ok: false, error: 'Unknown conversation identity.' };
      if (this.browserEngine?.contentGuard(6,facts(identity,request.identity==null||(request.identity===identity&&request.total===total)))!==true) {
        return { ok: false, error: 'Conversation changed during capture. Start again.' };
      }
      const native = this.browserEngine?.captureHistory(messages, offset);
      if (native != null) return native.ok ? { ...native, identity, total } : native;
      return {ok:false,error:'Required Rust snapshot capture engine unavailable.'};
    }

    canDiscardInactiveTab() {
      const engine=this.browserEngine;
      // Reject before DOM inspection when the tab or native state is unsafe.
      if(engine?.contentGuard(0,facts(typeof document!=='undefined'&&document.visibilityState==='hidden',
        this.provider?.supportsOptimizer,this.getCurrentSurface().optimizerEligible,
        !this.state.inlineQueueInFlight,engine?.contentControl(8)===0))!==true)return false;
      try{
        const composer=this.provider.getComposerMatch?.(document)?.element;
        if(engine.contentGuard(1,facts(composer,composer&&!String(this.provider.getComposerText(composer)||'').trim()))!==true)return false;
        const state=this.provider.getGenerationState?.(document);
        if(engine.contentGuard(2,facts(state,!state?.generating,!state?.deepResearchActive,!state?.hasActiveStopButton,!state?.hasResultStreaming,!state?.hasActiveToolOrResearch))!==true)return false;
        const noModal=!document.querySelector('[role="dialog"], [aria-modal="true"]');
        if(!noModal)return false;
        const noFiles=!Array.from(document.querySelectorAll('input[type="file"]')).some(input=>input.files?.length);
        if(!noFiles)return false;
        const noPlayback=!Array.from(document.querySelectorAll('audio,video')).some(media=>media.paused===false);
        if(!noPlayback)return false;
        const noUpload=!document.querySelector('[data-state="uploading"], [data-testid*="upload-progress"], [aria-label*="Uploading"]');
        return engine.contentGuard(3,facts(noModal,noFiles,noPlayback,noUpload))===true;
      }catch{return false;}
    }

    getCurrentSurface() {
      if (this.provider && typeof this.provider.getCurrentSurface === 'function') {
        return this.provider.getCurrentSurface(typeof document !== 'undefined' ? document : null);
      }
      if (this.provider && typeof this.provider.classifyChatGPTSurface === 'function') {
        const loc = typeof window !== 'undefined' ? window.location : (typeof location !== 'undefined' ? location : '');
        return this.provider.classifyChatGPTSurface(loc);
      }
      return {
        provider: this.provider?.id || 'chatgpt',
        type: 'unsupported',
        conversationId: null,
        key: `${this.provider?.id || 'chatgpt'}:unsupported`,
        surface: 'unsupported',
        optimizerEligible: false,
        allowFallbackDiscovery: false,
        pathname: ''
      };
    }

    setupRouteWatcher() {
      const win = typeof window !== 'undefined' ? window : null;
      if (!win) return;

      const notify = () => this.handleRouteChange();
      if(!this.state.routeWatcherAttached){
        win.addEventListener('popstate', notify);
        win.addEventListener('hashchange', notify);
      }

      if (win.history && !cpoHistoryPatched) {
        const wrap = (method) => {
          const original = win.history[method];
          if (typeof original !== 'function') return;
          win.history[method] = function patchedHistoryState(...args) {
            const result = original.apply(this, args);
            notify();
            return result;
          };
        };
        wrap('pushState');
        wrap('replaceState');
        cpoHistoryPatched = true;
      }

      if (!this.state.rootObserver && typeof MutationObserver !== 'undefined') {
        this.state.rootObserver = new MutationObserver(() => {
          if (!this.state.optimizerBound || !this.state.container) return;
          const attached = typeof document !== 'undefined' && typeof document.contains === 'function'
            ? document.contains(this.state.container)
            : true;
          if (!attached) {
            this.handleRouteChange(true);
          }
        });
        const root = typeof document !== 'undefined'
          ? (document.documentElement || document.body)
          : null;
        if (root) {
          this.state.rootObserver.observe(root, { childList: true, subtree: true });
        }
      }

      this.state.routeWatcherAttached = true;
    }

    handleRouteChange(force = false) {
      if (!this.extensionActive || !this.provider?.supportsOptimizer) return;

      const surface = this.getCurrentSurface();
      const nextKey = surface.key;
      const containerDetached = !!(this.state.container && typeof document !== 'undefined' && typeof document.contains === 'function' && !document.contains(this.state.container));
      const action=this.browserEngine?.contentRoute(facts(this.provider?.supportsOptimizer,force,nextKey===this.state.routeKey,containerDetached,surface.optimizerEligible,this.config.enabled));
      if(action===0)return;
      this.state.routeKey=nextKey;
      this.unbindOptimizer();
      if(action===2)this.bindOptimizer();
    }

    // Only scalar counts cross the WASM boundary. Never pass DOM nodes or
    // conversation text into linear memory, and never run WASM for queue-only sites.
    loadRustCore() {
      if (this.nativeCore) return Promise.resolve(true);
      if (this.nativeCoreLoading) return this.nativeCoreLoading;
      if (this.nativeCoreState === 'unavailable') return Promise.resolve(false);
      if (typeof WebAssembly === 'undefined' || typeof chrome === 'undefined' ||
          typeof chrome.runtime?.getURL !== 'function' || typeof fetch !== 'function') {
        this.nativeCoreState = 'unavailable';
        return Promise.resolve(false);
      }
      this.nativeCoreState = 'loading';
      this.nativeCoreLoading = (async () => {
        try {
          const response = await fetch(chrome.runtime.getURL('optimizer_core.wasm'));
          if (!response.ok) throw new Error('WASM resource unavailable: ' + response.status);
          const result = await WebAssembly.instantiate(await response.arrayBuffer(), {});
          const core = /** @type {Record<string, (...args: number[]) => number>} */ (
            /** @type {unknown} */ (result.instance.exports)
          );
          const required = ['cpo_abi_version', 'cpo_visible_count', 'cpo_expand_count',
            'cpo_hidden_count', 'cpo_offscreen_end', 'cpo_batch_count',
            'cpo_resource_units', 'cpo_adaptive_window', 'cpo_image_surface_bytes', 'cpo_can_evict_playback'];
          if (!required.every(name => typeof core[name] === 'function') ||
              core.cpo_abi_version() !== 4) {
            throw new Error('Rust optimizer ABI mismatch');
          }
          const memory = result.instance.exports.memory;
          this.nativeMemoryBytes = memory instanceof WebAssembly.Memory ? memory.buffer.byteLength : 0;
          this.nativeCore = core;
          this.nativeCoreState = 'Rust/WASM';
          return true;
        } catch (error) {
          this.nativeCoreState = 'unavailable';
          console.warn('CPO: Required Rust optimizer unavailable.', error);
          return false;
        } finally {
          this.nativeCoreLoading = null;
        }
      })();
      return this.nativeCoreLoading;
    }

    policyCount(value, fallback = 0) {
      const number = Number(value);
      return Number.isFinite(number) && number > 0
        ? Math.min(0xffffffff, Math.floor(number))
        : fallback;
    }

    policyCall(name, args) {
      try {
        if(!this.nativeCore)throw new Error('Required Rust optimizer policy unavailable.');
        return this.nativeCore[name](...args)>>>0;
      } catch(error) {
        this.nativeCore=null;
        this.nativeMemoryBytes=0;
        this.nativeCoreState='unavailable';
        if(this.state.optimizerBound||this.state.hiddenCount)this.unbindOptimizer();
        throw error;
      }
    }

    policyVisible(total, expanded = 0) {
      const count = this.policyCount(total);
      const configured = this.policyCount(this.config.windowSize, 50);
      const requested = this.policyCount(expanded);
      return this.policyCall('cpo_visible_count', [count, configured, requested]);
    }

    policyBatch(hidden) {
      const count = this.policyCount(hidden);
      const batch = this.policyCount(this.config.batchSize, 25);
      return this.policyCall('cpo_batch_count', [count, batch]);
    }

    // A bounded, on-demand scan of recent turns. Counts only, no retained DOM
    // references or copied message strings. Never call during token mutations.
    sampleResources(messages) {
      const nativeSample = this.browserEngine?.sample(messages);
      if (nativeSample) return nativeSample;
      return {time:Date.now(),totalTurns:messages.length,sampledTurns:0,nodes:0,textChars:0,
        images:0,media:0,surfaces:0,truncatedTurns:0,units:0,available:false};
    }

    getResourceSample(messages) {
      const current = this.resourceSample;
      if (current && current.totalTurns === messages.length &&
          this.browserEngine?.cacheValid(2, current.time, true, true) === true) return current;
      this.resourceSample = this.sampleResources(messages);
      return this.resourceSample;
    }

    getResourceDiagnostics(messages) {
      const sample = this.getResourceSample(messages);
      // Chromium-only, implementation-specific heap metric; not tab RSS.
      const memory = typeof performance !== 'undefined' ?
        (/** @type {Performance & {memory?: {usedJSHeapSize?: number}}} */ (performance)).memory : null;
      const used = memory?.usedJSHeapSize;
      return {
        ...sample,
        usedJsHeapBytes: typeof used === 'number' && Number.isFinite(used) ? used : null,
        wasmLinearBytes: (this.nativeMemoryBytes || 0) + (this.browserEngine?.memoryBytes || 0),
        cachedMessageRefs: this._cachedMessages?.length || 0,
        mediaEviction: { ...this.mediaStats },
        adaptiveEnabled: this.config.adaptiveBudget === true,
        budget: this.policyCount(this.config.resourceBudget, 8000),
        adaptiveTarget: this.state.adaptiveTarget || 0,
        manuallyExpanded: (this.state.manualVisibleCount || 0) > 0
      };
    }

    policyAdaptiveTarget(messages) {
      const total = messages.length;
      const configured = this.policyCount(this.config.windowSize, 50);
      const sample = this.getResourceSample(messages);
      const budget = this.policyCount(this.config.resourceBudget, 8000);
      const args = [total, configured, sample.sampledTurns, sample.units, budget];
      return this.policyCall('cpo_adaptive_window', args);
    }

    // Do not shrink an already displayed history window over an edit,
    // selection, or active response. Unknown activity state is conservative.
    canShrinkAdaptiveWindow(messages) {
      if (typeof document === 'undefined') return false;
      try {
        const focus = document.activeElement;
        const selection = document.getSelection?.();
        const selected = selection && !selection.isCollapsed;
        if (messages.some(message =>
          (focus && message.contains?.(focus)) ||
          (selected && (message.contains?.(selection.anchorNode) || message.contains?.(selection.focusNode))))) return false;
        const state = this.provider?.getGenerationState?.(document);
        return !!state && !state.generating && !state.deepResearchActive &&
          !state.hasActiveStopButton && !state.hasResultStreaming && !state.hasActiveToolOrResearch;
      } catch { return false; }
    }

    loadRustBrowserEngine() {
      if (this.browserEngineReady) return this.browserEngineReady;
      if (typeof globalThis.CpoRustBrowserBridge !== 'function') return Promise.resolve(false);
      const engine = new globalThis.CpoRustBrowserBridge(this);
      this.browserEngine = engine;
      this.browserEngineReady = engine.load().then(ready => {
        if (!ready) return false;
        this.provider?.setNativeMessageDiscovery?.((adapter, doc, root) =>
          engine.discover(adapter, doc, root));
        this.provider?.setNativeLifecycle?.(engine);
        this.provider?.setNativeSelectorEngine?.(engine);
        this.clearMessageCache();
        this.resourceSample = null;
        if (this.state.optimizerBound && this.config.enabled) this.refresh();
        return true;
      }).catch(error => { engine.fail(error); return false; });
      return this.browserEngineReady;
    }

    get nativeSubmissionActive() {
      return (this.browserEngine?.contentControl(8)??0)!==0;
    }

    async performNativeSubmission(message) {
      if (this.nativeSubmissionActive) return { ok:false,error:'Another native submission is pending.' };
      if (!await this.loadRustBrowserEngine() || !this.browserEngine?.exports) return {ok:false,error:'Native execution unavailable before submission.'};
      const engine=this.browserEngine;
      if(engine.contentControl(5)!==1)return {ok:false,error:'Another native submission is pending or native controller unavailable.'};
      const provider=this.provider;
      const code={chatgpt:1,gemini:2,claude:3}[provider?.id]||0;
      const queued=String(message.text||'');
      const normalize=value=>String(value||'').replace(/\u200b/g,'').trim();
      const identityValid=()=>!!message.expectedKey && provider?.getConversationIdentity(location.href)?.key===message.expectedKey;
      const connected=node=>!!node&&node.isConnected!==false;
      const describe=element=>({tagName:element?.tagName||'',id:element?.id||'',disabled:!!element?.disabled});
      let composer=null,original='';
      let composerMatch=null,buttonMatch=null;
      const failure=(signal,error,extra={})=>({ok:false,error,details:{
        compatibilityFailure:signal,signalKey:signal,provider:provider?.name||'',url:location.href,title:document.title,
        composerSelector:composerMatch?.selector||'',composerSignal:composerMatch?.signalKey||'composer',
        composer:describe(composer),...extra}});
      const restore=()=>{
        if(engine.contentControl(8)!==2||!composer)return {restored:false};
        const current=engine.composerRead(code,composer);
        const flags=(Number(current!=null&&normalize(current)===normalize(queued))<<2)|
          (Number(identityValid())<<5)|(Number(connected(composer))<<6);
        if(engine.submitStage(2,flags)!==8)return {restored:false,draftPreserved:true};
        return {restored:engine.composerWrite(code,composer,original,1)===true};
      };
      try {
        if(engine.contentGuard(7,facts(code,queued,identityValid()))!==true)return failure('submission','Conversation changed before native submission.');
        composerMatch=provider.getSelectorMatch(document,'composer',(node,selector)=>
          !node.closest?.('#cpo-root')&&provider.isComposerElement(node,{selector,source:'document'})&&
          (code===1||provider.getComposerFromEventTarget(node)===node));
        composer=composerMatch?.element;
        original=engine.composerRead(code,composer)??'';
        const flags=Number(!!composer)|(Number(!!normalize(original))<<1)|(Number(identityValid())<<5)|(Number(connected(composer))<<6);
        const action=engine.submitStage(0,flags);
        if(action===1)return failure('composer','Canonical composer contains pending user content; queued send deferred to preserve the draft.',{composerConflict:true,deferred:true,pendingTextLength:original.length});
        if(action!==2)return failure('composer','Required composer signal or conversation identity unavailable.');
        if(engine.contentControl(6)!==1)return failure('submission','Native write authorization unavailable.');
        if(engine.composerWrite(code,composer,queued,1)!==true)return failure('submission','Native composer write failed.',restore());
        await new Promise(resolve=>setTimeout(resolve,700));
        const current=engine.composerRead(code,composer);
        buttonMatch=provider.getSendActionMatch(document);
        const button=buttonMatch?.element;
        const enabled=connected(button)&&!button.disabled&&button.getAttribute?.('aria-disabled')!=='true';
        const stageFlags=()=>Number(!!composer)|(Number(current!=null&&normalize(engine.composerRead(code,composer))===normalize(queued))<<2)|
          (Number(!!button)<<3)|(Number(enabled&&!button.disabled&&button.getAttribute?.('aria-disabled')!=='true')<<4)|
          (Number(identityValid())<<5)|(Number(connected(composer)&&connected(button||composer))<<6);
        const next=engine.submitStage(1,stageFlags());
        if(next!==6){
          if(next===3)return failure('composer','Composer changed while queued message was pending; draft preserved.',{composerConflict:true,deferred:true,draftPreserved:true});
          return failure('sendButton','Send action unavailable, disabled, or target changed.',restore());
        }
        const authorized=await globalThis.CpoBrowserApi.invoke('runtimeSend',{action:'authorizeNativeQueueClick',token:message.token});
        if(engine.contentGuard(8,facts(authorized?.ok,provider.getSendActionMatch(document)?.element===button))!==true||engine.submitStage(1,stageFlags())!==6)
          return failure('submission','Queue authorization or composer state changed before click.',restore());
        // From this point the outcome may be uncertain; never restore or
        // invoke a second submission implementation after a click attempt.
        if(engine.contentControl(7)!==1)return failure('submission','Native click authorization unavailable.',restore());
        if(engine.click(button)!==true)return failure('submission','Native click could not be confirmed.',{failureClass:'submission-unconfirmed'});
        return {ok:true,details:{composerSelector:composerMatch.selector,composerSignal:composerMatch.signalKey,
          sendButtonSelector:buttonMatch.selector,sendButtonSignal:buttonMatch.signalKey,
          messageLength:queued.length,url:location.href,title:document.title,provider:provider.name}};
      } catch(error) {
        return failure('submission',error?.message||'Native submission failed.',restore());
      } finally { engine.contentControl(9); }
    }

    async bindOptimizer() {
      if (!this.extensionActive || !this.provider?.supportsOptimizer) return;
      const surface = this.getCurrentSurface();
      if (!surface.optimizerEligible || !this.config.enabled) {
        this.unbindOptimizer();
        return;
      }

      if(!this.browserEngine?.exports){if(!await this.loadRustBrowserEngine())return;}
      const epoch=this.browserEngine.contentControl(0);
      if(!epoch)return;
      const ready=await Promise.all([this.loadRustCore(),this.loadRustBrowserEngine()]);
      if(this.browserEngine?.contentControl(1,epoch)!==1)return;
      if(!ready.every(Boolean)||!this.nativeCore||!this.browserEngine?.exports){
        this.unbindOptimizer();
        console.warn('CPO: Optimizer disabled because required Rust engines are unavailable.');
        return;
      }
      if(!this.extensionActive||!this.config.enabled||!this.getCurrentSurface().optimizerEligible)return;
      this.setupContainer();
      this.markConversationRoot();
      this.provider?.setTurnScanCacheEnabled?.(true);
      this.setupObservers();
      this.refresh();
      if(this.browserEngine?.contentControl(1,epoch)===1)this.state.optimizerBound = true;
    }

    unbindOptimizer() {
      this.browserEngine?.contentControl(2);
      this.provider?.setTurnScanCacheEnabled?.(false);
      this.disable();
      this.clearConversationRoot();
      this.state.optimizerBound = false;
      this.state.container = null;
    }

    markConversationRoot() {
      this.clearConversationRoot();
      const root = this.state.container;
      if (root?.classList) {
        root.classList.add('cpo-conversation-root');
        if (this.config.enabled) {
          root.classList.add('cpo-active');
        }
      }
    }

    clearConversationRoot() {
      const marked = [];
      if (this.state.container) {
        marked.push(this.state.container);
      }
      if (typeof document !== 'undefined' && typeof document.querySelectorAll === 'function') {
        marked.push(...Array.from(document.querySelectorAll('.cpo-conversation-root')));
      }
      for (const el of new Set(marked)) {
        el.classList?.remove('cpo-conversation-root');
        el.classList?.remove('cpo-active');
      }
      if (typeof document !== 'undefined') {
        document.documentElement?.classList?.remove('cpo-active');
      }
    }

    setupComposerQueueShortcut() {
      if (this.state.enterQueueListenerAttached) return;

      const target = typeof window !== 'undefined' ? window : (typeof document !== 'undefined' ? document : null);
      if (!target) return;

      target.addEventListener('keydown', (event) => {
        this.handleComposerKeydown(event);
      }, true);

      this.setupNativeSubmissionObserver(target);

      this.state.enterQueueListenerAttached = true;
    }

    setupNativeSubmissionObserver(target) {
      if (this.state.submissionObserverAttached) return;

      const markSubmission = () => {
        const diags = this.state.enterDiagnostics;
        if (diags && diags.length > 0) {
          const lastDiag = diags[diags.length - 1];
          if ((globalThis.CpoQueueEngine?.timestampMath?.(1,Date.now(),lastDiag.timestamp)??Infinity)<1000) {
            lastDiag.nativeSubmissionObserved = true;
          }
        }
      };

      target.addEventListener('submit', markSubmission, true);
      target.addEventListener('click', (event) => {
        const sendAction = this.provider && typeof this.provider.getSendActionFromEventTarget === 'function'
          ? this.provider.getSendActionFromEventTarget(event.target)
          : null;
        if (sendAction?.element) {
          markSubmission();
        }
      }, true);

      this.state.submissionObserverAttached = true;
    }

    recordEnterDiagnostic(diagnostic) {
      if (!this.state.enterDiagnostics) {
        this.state.enterDiagnostics = [];
      }
      this.state.enterDiagnostics.push(diagnostic);
      if (this.state.enterDiagnostics.length > 50) {
        this.state.enterDiagnostics.shift();
      }

      if (typeof chrome !== 'undefined' && chrome.runtime?.sendMessage) {
        try {
          chrome.runtime.sendMessage({
            action: 'logAutomationEvent',
            source: 'composer-enter',
            level: diagnostic.interception ? 'info' : 'debug',
            message: diagnostic.interception
              ? 'Composer Enter intercepted for queue'
              : 'Composer Enter not intercepted',
            details: { ...diagnostic }
          }, () => {
            if (chrome.runtime?.lastError) {}
          });
        } catch {
          // ignore error if sendMessage throws
        }
      }
    }

    handleComposerKeydown(event) {
      const engine=globalThis.CpoQueueEngine;
      // The browser supplies raw modifier facts and key text. Rust
      // classifies Enter, modifiers and IME before any interception.
      if(!this.extensionActive||!this.browserEngine?.exports||!this.provider||engine?.keyboardEvent?.(event)!==1)return;

      const composerMatch = this.provider?.id === 'chatgpt' && typeof this.provider.getComposerMatchFromEventTarget === 'function'
        ? this.provider.getComposerMatchFromEventTarget(event.target, '#cpo-root')
        : null;
      const composer = composerMatch?.element || this.getComposerFromEventTarget(event.target);
      if (!composer) return;

      const text = this.getComposerText(composer).trim();
      if (!text) return;

      const genState = this.getGenerationState();
      const isGenerating = !!genState.generating;

      const eventPhase = event.eventPhase || 0;
      const defaultPrevented = !!event.defaultPrevented;
      const diagnostic = {
        timestamp: Date.now(),
        key: 'Enter',
        composerMatch: {
          matched: true,
          selector: composerMatch?.selector || null,
          signalKey: composerMatch?.signalKey || 'composer',
          tagName: (composer.tagName || '').toLowerCase(),
          id: composer.id || '',
          testId: composer.getAttribute?.('data-testid') || '',
          isContentEditable: composer.getAttribute?.('contenteditable') === 'true'
        },
        eventPhase,
        defaultPrevented,
        modifiers: {
          shift: !!event.shiftKey,
          alt: !!event.altKey,
          ctrl: !!event.ctrlKey,
          meta: !!event.metaKey
        },
        isComposing: false,
        textLength: text.length,
        hasText: true,
        matchedGenerationSignals: {
          generating: isGenerating,
          hasActiveStopButton: !!genState.hasActiveStopButton,
          hasResultStreaming: !!genState.hasResultStreaming,
          hasActiveToolOrResearch: !!genState.hasActiveToolOrResearch,
          deepResearchActive: !!genState.deepResearchActive,
          matchedResearchMarker: genState.matchedResearchMarker || null,
          researchStatusPreview: genState.researchStatusPreview || null,
          hasError: !!genState.hasError,
          hasTryAgainButton: !!genState.hasTryAgainButton
        },
        interception: false,
        enqueueResult: 'none',
        nativeSubmissionObserved: false
      };

      const now=Date.now();
      const decision=engine.numeric('cpo_enter_action',[Number(isGenerating) |
        (Number(!!this.state.inlineQueueInFlight)<<1) |
        (Number(this.state.lastQueuedText===text)<<2),engine.timestampMath(1,now,this.state.lastQueuedAt||0)]);
      if(decision==null)return;
      if (decision===0) {
        this.recordEnterDiagnostic(diagnostic);
        return;
      }

      event.preventDefault();
      event.stopPropagation();

      if (typeof event.stopImmediatePropagation === 'function') {
        event.stopImmediatePropagation();
      }

      diagnostic.interception = true;

      if (decision===1) {
        diagnostic.enqueueResult = 'suppressed-inflight';
        this.recordEnterDiagnostic(diagnostic);
        return;
      }

      if (decision===2) {
        diagnostic.enqueueResult = 'suppressed-duplicate';
        this.recordEnterDiagnostic(diagnostic);
        return;
      }

      diagnostic.enqueueResult = 'pending';
      this.recordEnterDiagnostic(diagnostic);
      this.queueComposerMessage(text, composer, diagnostic);
    }

    getComposerFromEventTarget(target) {
      if (this.provider && typeof this.provider.getComposerFromEventTarget === 'function') {
        return this.provider.getComposerFromEventTarget(target, '#cpo-root');
      }

      return null;
    }

    getComposerText(composer) {
      if (!composer) return '';

      if (this.provider && typeof this.provider.getComposerText === 'function') {
        return this.provider.getComposerText(composer);
      }

      if (composer.tagName && composer.tagName.toLowerCase() === 'textarea') {
        return composer.value || '';
      }

      return composer.innerText || composer.textContent || '';
    }

    clearComposer(composer) {
      if (!composer) return;

      if (this.provider && typeof this.provider.clearComposer === 'function') {
        this.provider.clearComposer(composer);
        return;
      }

      if (typeof composer.focus === 'function') {
        composer.focus();
      }

      if (composer.tagName && composer.tagName.toLowerCase() === 'textarea') {
        composer.value = '';
      } else {
        composer.textContent = '';
      }

      if (typeof InputEvent !== 'undefined') {
        composer.dispatchEvent(new InputEvent('input', {
          bubbles: true,
          inputType: 'deleteContentBackward',
          data: null
        }));
      }
    }

    isChatGPTGenerating() {
      const state = this.getGenerationState();
      return state.generating;
    }

    getGenerationState() {
      if (this.provider && typeof this.provider.getGenerationState === 'function') {
        return this.provider.getGenerationState(document);
      }

      return {
        generating: false,
        hasActiveStopButton: false,
        hasResultStreaming: false,
        hasActiveToolOrResearch: false,
        deepResearchActive: false,
        matchedResearchMarker: null,
        researchStatusPreview: null,
        hasError: false,
        hasDeliveryTimedOut: false,
        hasTryAgainButton: false,
        errorSnippet: '',
        matchedError: '',
        statusUnknown: true,
        compatibilityState: 'unknown',
        url: typeof location !== 'undefined' ? location.href : '',
        title: typeof document !== 'undefined' ? document.title : ''
      };
    }

    getCompatibilityDiagnostics() {
      if (this.provider && typeof this.provider.getCompatibilityDiagnostics === 'function') {
        return this.provider.getCompatibilityDiagnostics(document);
      }

      return {
        provider: this.provider?.id || null,
        root: { matched: false, selector: null, signalKey: 'mainRoot' },
        composer: { matched: false, selector: null, signalKey: 'composer' },
        sendAction: { matched: false, selector: null, signalKey: 'sendButton' },
        messages: { matched: false, count: 0, selector: null, signalKey: 'messages', state: 'unsupported' },
        requiredFailures: []
      };
    }

    queueComposerMessage(text, composer, diagnostic = null) {
      this.state.inlineQueueInFlight = true;
      this.state.lastQueuedAt = Date.now();
      this.state.lastQueuedText = text;
      const queuedText = text;
      const pendingBubble = this.addPendingQueueBubble(queuedText);

      if (typeof chrome !== 'undefined' && chrome.runtime?.sendMessage) {
        try {
          const locationOrUrl = typeof window !== 'undefined' ? window.location : (typeof location !== 'undefined' ? location : '');
          const conversationIdentity = this.provider && typeof this.provider.getConversationIdentity === 'function'
            ? this.provider.getConversationIdentity(locationOrUrl)
            : null;

          chrome.runtime.sendMessage({
            action: 'enqueueMessage',
            message: text,
            source: 'composer-enter',
            position: 'end',
            waitForIdleBeforeStart: true,
            conversationIdentity
          }, (response) => {
            const error = chrome.runtime?.lastError;
            this.state.inlineQueueInFlight = false;

            if (error || !response || !response.ok) {
              const errMsg = error?.message || response?.error || 'Could not add message to queue.';
              this.removePendingQueueBubble(pendingBubble);
              if (diagnostic) {
                diagnostic.enqueueResult = 'error: ' + errMsg;
              }
              this.showInlineQueueToast(errMsg, 'error');
              return;
            }

            if (diagnostic) {
              diagnostic.enqueueResult = 'success';
            }
            if (pendingBubble?.label) {
              pendingBubble.label.textContent = 'Queued for next turn';
            }

            // Only clear the text that was captured for this enqueue. If the
            // user edited the composer while the background acknowledged the
            // queue request, keep the newer draft instead of clearing it.
            const currentText = this.getComposerText(composer);
            if (currentText === queuedText) {
              this.clearComposer(composer);
            } else if (diagnostic) {
              diagnostic.composerDraftPreserved = true;
            }

            this.showInlineQueueToast('Queued to send after the current response.');
          });
        } catch (err) {
          this.state.inlineQueueInFlight = false;
          this.removePendingQueueBubble(pendingBubble);
          if (diagnostic) {
            diagnostic.enqueueResult = 'error: ' + (err.message || 'runtime sendMessage failed');
          }
          this.showInlineQueueToast(err.message || 'Could not add message to queue.', 'error');
        }
      } else {
        this.state.inlineQueueInFlight = false;
        this.removePendingQueueBubble(pendingBubble);
        if (diagnostic) {
          diagnostic.enqueueResult = 'error: chrome.runtime unavailable';
        }
      }
    }

    addPendingQueueBubble(text) {
      try {
        const messages = this.getMessageNodes();
        let container = this.state.container;
        if (!container || (messages.length && !messages.every(message => container.contains?.(message)))) {
          container = messages[0]?.parentElement || this.getMainRoot() || document.body;
          while (container && messages.length &&
            !messages.every(message => container.contains?.(message))) {
            container = container.parentElement;
          }
        }
        if (!container || typeof container.appendChild !== 'function') return null;

        const bubble = document.createElement('div');
        bubble.setAttribute('class', 'cpo-pending-queue-message');
        bubble.setAttribute('role', 'status');
        bubble.setAttribute('aria-live', 'polite');
        const label = document.createElement('div');
        label.setAttribute('class', 'cpo-pending-queue-label');
        label.textContent = 'Adding to queue…';
        const body = document.createElement('div');
        body.setAttribute('class', 'cpo-pending-queue-text');
        body.textContent = String(text);
        bubble.appendChild(label);
        bubble.appendChild(body);
        container.appendChild(bubble);

        const record = { text: String(text), baselineCount: messages.length, element: bubble, label };
        this.state.pendingQueueBubbles ||= [];
        this.state.pendingQueueBubbles.push(record);
        this.observePendingQueueBubbles();
        return record;
      } catch {
        return null;
      }
    }

    observePendingQueueBubbles() {
      if (this.state.pendingQueueObserver || typeof MutationObserver === 'undefined') return;
      const target = document.body || this.state.container;
      if (!target) return;
      const observer = new MutationObserver(() => this.reconcilePendingQueueBubbles());
      observer.observe(target, { childList: true, subtree: true, characterData: true });
      this.state.pendingQueueObserver = observer;
    }

    removePendingQueueBubble(record) {
      if (!record) return;
      if (record.element?.parentElement) {
        record.element.parentElement.removeChild(record.element);
      }
      this.state.pendingQueueBubbles = (this.state.pendingQueueBubbles || []).filter(item => item !== record);
      if (!this.state.pendingQueueBubbles.length) {
        this.state.pendingQueueObserver?.disconnect();
        this.state.pendingQueueObserver = null;
      }
    }

    reconcilePendingQueueBubbles() {
      const pending = this.state.pendingQueueBubbles || [];
      if (!pending.length) {
        this.state.pendingQueueObserver?.disconnect();
        this.state.pendingQueueObserver = null;
        return;
      }
      this.clearMessageCache();
      const messages = this.getMessageNodes();
      const normalize = value => String(value || '').replace(/\u200b/g, '').replace(/\s+/g, ' ').trim();
      const remaining = [];
      for (const record of pending) {
        const start = Math.min(record.baselineCount, messages.length);
        const sent = messages.slice(start).some(node => {
          if (!node || node === record.element || record.element?.contains?.(node)) return false;
          const role = node.getAttribute?.('data-message-author-role') ||
            node.querySelector?.('[data-message-author-role]')?.getAttribute?.('data-message-author-role') || '';
          if (role && role !== 'user') return false;
          return normalize(node.innerText || node.textContent) === normalize(record.text);
        });
        if (sent) {
          if (record.element?.parentElement) record.element.parentElement.removeChild(record.element);
        } else {
          remaining.push(record);
        }
      }
      this.state.pendingQueueBubbles = remaining;
      if (!remaining.length) {
        this.state.pendingQueueObserver?.disconnect();
        this.state.pendingQueueObserver = null;
      }
    }

    showInlineQueueToast(message, type = 'success') {
      const existing = document.querySelector('.cpo-inline-queue-toast');
      if (existing && existing.parentNode) {
        existing.parentNode.removeChild(existing);
      }

      const toast = document.createElement('div');
      toast.className = `cpo-inline-queue-toast cpo-inline-queue-toast-${type}`;
      toast.textContent = message;
      document.body.appendChild(toast);

      if (typeof requestAnimationFrame === 'function') {
        requestAnimationFrame(() => {
          toast.classList.add('cpo-inline-queue-toast-visible');
        });
      } else {
        toast.classList.add('cpo-inline-queue-toast-visible');
      }

      setTimeout(() => {
        toast.classList.remove('cpo-inline-queue-toast-visible');
        setTimeout(() => {
          if (toast.parentNode) {
            toast.parentNode.removeChild(toast);
          }
        }, 180);
      }, 2200);
    }

    async waitForMessages() {
      return new Promise((resolve) => {
        let attempts = 0;
        const isTestEnv = typeof process !== 'undefined' && process.env && process.env.NODE_ENV === 'test';
        const maxAttempts = isTestEnv ? 1 : 120;

        const check = () => {
          if (!this.extensionActive) {
            resolve();
            return;
          }
          const messages = this.getMessageNodes();

          if (messages.length > 0 || attempts >= maxAttempts) {
            resolve();
            return;
          }

          attempts++;
          setTimeout(check, isTestEnv ? 10 : 250);
        };

        check();
      });
    }

    getMainRoot() {
      if (this.provider && typeof this.provider.getMainRoot === 'function') {
        return this.provider.getMainRoot(document);
      }

      return document.body || null;
    }

    clearMessageCache() {
      clearTimeout(this._messageCacheTimer);
      this._messageCacheTimer = null;
      this._cachedMessages = null;
      this._cacheTimestamp = null;
    }

    getMessageNodes() {
      const cached = this._cachedMessages;
      if (cached && this.browserEngine?.cacheNodesValid(0, this._cacheTimestamp, cached) === true) {
        return cached;
      }

      this.clearMessageCache();
      const surface = this.getCurrentSurface();
      if (this.provider?.supportsOptimizer && !surface.optimizerEligible) {
        return [];
      }

      const started = typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now();
      const mainRoot = this.getMainRoot();
      let messages = [];

      if (this.provider && typeof this.provider.getMessageNodes === 'function') {
        messages = this.provider.getMessageNodes(document, mainRoot);
      } else {
        messages = this.getFallbackMessages(mainRoot);
      }

      this.state.perf.scans++;
      this.state.perf.lastScanMs = Math.round(((typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now()) - started) * 10) / 10;
      if (messages && messages.length > 0) {
        if (!this._loggedSelector) {
          const compatibility = this.getCompatibilityDiagnostics();
          this._loggedSelector = compatibility.messages.selector || compatibility.messages.signalKey || 'none';
          console.log(`CPO: Found ${messages.length} messages using ${this.provider?.name || 'ChatGPT'} adapter (${this._loggedSelector})`);
        }

        this._cachedMessages = messages;
        this._cacheTimestamp = Date.now();
        this._messageCacheTimer = setTimeout(() => this.clearMessageCache(), this.browserEngine?.cacheTtl(0) ?? 800);
        // Avoid keeping a Node test process alive; browsers return a number.
        if (typeof this._messageCacheTimer?.unref === 'function') this._messageCacheTimer.unref();

        return messages;
      }

      const now = Date.now();
      if (now - this._lastNoMessageLog > 5000) {
        console.warn(`CPO: No ${this.provider?.name || 'ChatGPT'} messages found. Open a conversation with visible messages, then refresh the tab.`);
        this._lastNoMessageLog = now;
      }

      return [];
    }

    normalizeMessageNode(node, mainRoot) {
      if (this.provider && typeof this.provider.normalizeMessageNode === 'function') {
        return this.provider.normalizeMessageNode(node, mainRoot);
      }

      return null;
    }

    isValidMessageNode(node, mainRoot) {
      if (this.provider && typeof this.provider.isValidMessageNode === 'function') {
        return this.provider.isValidMessageNode(node, mainRoot);
      }

      return false;
    }

    getFallbackMessages(mainRoot = this.getMainRoot()) {
      if (this.provider && typeof this.provider.getFallbackMessages === 'function') {
        return this.provider.getFallbackMessages(document, mainRoot);
      }

      return [];
    }

    isValidFallbackNode(node, mainRoot) {
      if (this.provider && typeof this.provider.isValidFallbackNode === 'function') {
        return this.provider.isValidFallbackNode(node, mainRoot);
      }

      return false;
    }


    setupContainer() {
      const messages = this.getMessageNodes();

      if (messages.length === 0) {
        this.state.container = this.getMainRoot();
        return;
      }

      let container = messages[0].parentElement;
      let containsAll = messages.every((msg) => container && container.contains(msg));

      while (!containsAll && container && container.parentElement) {
        container = container.parentElement;
        containsAll = messages.every((msg) => container && container.contains(msg));

        if (container === document.body || container === document.documentElement) {
          break;
        }
      }

      if (!containsAll || !container) {
        const candidates = [
          this.getMainRoot(),
          messages[0].parentElement
        ].filter(Boolean);

        for (const candidate of candidates) {
          if (messages.every((msg) => candidate.contains(msg))) {
            container = candidate;
            break;
          }
        }
      }

      this.state.container = container || this.getMainRoot();

      console.log(
        'CPO: Selected container:',
        this.state.container?.tagName,
        'Messages:',
        messages.length
      );
    }

    setupObservers() {
      if (!this.state.container) {
        this.state.container = this.getMainRoot();
      }

      if (this.state.mutationObserver) {
        this.state.mutationObserver.disconnect();
      }

      if (this.state.observer) {
        this.state.observer.disconnect();
        this.state.observer = null;
      }

      this.state.mutationObserver = new MutationObserver((mutations) => {
        this.provider?.invalidateTurnScanCache?.(mutations);
        this.handleMutations(mutations);
      });

      this.state.mutationObserver.observe(this.state.container, {
        childList: true,
        characterData: true,
        subtree: true,
        attributes: true,
        attributeFilter: ['data-message-author-role', 'data-message-id', 'data-testid']
      });
    }

    handleMutations(mutations) {
      if (!this.config.enabled || !this.state.optimizerBound) return;

      // A normal streaming token changes the contents of an existing turn,
      // but not the number or order of turns. Do not rescan the entire chat.
      const structuralChange=this.browserEngine?.mutations(mutations,0,this.state.lastMessageCount===0);
      const decision=this.browserEngine?.contentMutation(facts(this.config.enabled,this.state.optimizerBound,structuralChange!=null,structuralChange));
      if(decision==null||decision===3){this.unbindOptimizer();return;}

      if (decision===0) {
        this.state.perf.mutationSkips++;
        return;
      }
      this.state.perf.mutationRefreshes++;
      this.resourceSample = null;
      this.clearMessageCache();
      clearTimeout(this.refreshTimeout);
      this.refreshTimeout = setTimeout(() => {
        if (!this.config.enabled || !this.state.optimizerBound) return;
        const count = this.getMessageNodes().length;
        if (this.browserEngine?.contentMutation(31,count,this.state.lastMessageCount)===2) {
          this.state.lastMessageCount = count;
          this.refresh();
        }
      }, this.browserEngine?.mutationDelay() ?? 700);
    }

    createMoreBanner() {
      const banner = document.createElement('div');
      banner.className = 'cpo-more-banner';

      const bannerContent = document.createElement('div');
      bannerContent.className = 'cpo-banner-content';

      const bannerText = document.createElement('span');
      bannerText.className = 'cpo-banner-text';
      bannerText.textContent = 'Show older messages';

      const bannerButton = document.createElement('button');
      bannerButton.className = 'cpo-banner-button';
      bannerButton.type = 'button';
      bannerButton.textContent = 'Load More';

      bannerContent.appendChild(bannerText);
      const resetButton = document.createElement('button');
      resetButton.className = 'cpo-banner-button cpo-reset-budget';
      resetButton.type = 'button';
      resetButton.textContent = 'Return to budget';
      resetButton.style.display = 'none';
      resetButton.addEventListener('click', () => {
        this.state.manualVisibleCount = 0;
        this.applyWindowing();
      });
      bannerContent.appendChild(bannerButton);
      bannerContent.appendChild(resetButton);
      banner.appendChild(bannerContent);

      bannerButton.addEventListener('click', () => {
        this.showOlderMessages();
      });

      return banner;
    }

    updateBanner() {
      if (!this.state.moreBanner) return;

      const button = this.state.moreBanner.querySelector('.cpo-banner-button');
      const text = this.state.moreBanner.querySelector('.cpo-banner-text');

      const reset = this.state.moreBanner.querySelector('.cpo-reset-budget');
      const expanded = this.config.adaptiveBudget === true &&
        (this.state.manualVisibleCount || 0) > (this.state.adaptiveTarget || 0);
      if (reset) reset.style.display = expanded ? '' : 'none';
      if (button) button.style.display = this.state.hiddenCount > 0 ? '' : 'none';
      if (this.state.hiddenCount > 0 || expanded) {
        const toShow = this.policyBatch(this.state.hiddenCount);
        button.textContent = `Load ${toShow} More`;
        text.textContent = `${this.state.hiddenCount} older messages hidden`;
        this.state.moreBanner.style.display = 'block';
      } else {
        this.state.moreBanner.style.display = 'none';
      }
    }

    showOlderMessages() {
      if(!this.nativeCore||!this.browserEngine?.exports){this.unbindOptimizer();return;}
      const messages = this.getMessageNodes();

      const currentVisible = this.state.visibleCount;
      const toShow = this.policyBatch(this.state.hiddenCount);

      const total = this.policyCount(messages.length);
      const current = this.policyCount(currentVisible);
      this.state.visibleCount = toShow === 0 ? Math.min(total, current) :
        this.policyCall('cpo_expand_count', [total, current, toShow]);
      if (this.config.adaptiveBudget) this.state.manualVisibleCount = this.state.visibleCount;
      this.applyWindowing(messages);
    }

    applyWindowing(messages = null) {
      if (!this.config.enabled) return;
      if(!this.nativeCore||!this.browserEngine?.exports){this.unbindOptimizer();return;}

      messages = messages || this.getMessageNodes();
      if (messages.length === 0) return;

      const started = typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now();
      // Native discovery already returns canonical DOM order.

      const totalMessages = messages.length;

      let targetVisible;
      if (this.config.adaptiveBudget === true) {
        this.state.adaptiveTarget = this.policyAdaptiveTarget(messages);
        const manual = this.state.manualVisibleCount || 0;
        const previous = this.state.visibleCount || 0;
        targetVisible = this.browserEngine?.windowVisible(totalMessages, this.state.adaptiveTarget, manual, previous, true);
        if(targetVisible==null){this.unbindOptimizer();return;}
        if (targetVisible < previous && !this.canShrinkAdaptiveWindow(messages)) {
          targetVisible = this.browserEngine?.windowVisible(totalMessages, this.state.adaptiveTarget, manual, previous, false);
          if(targetVisible==null){this.unbindOptimizer();return;}
        }
      } else {
        this.state.adaptiveTarget = 0;
        targetVisible = this.policyVisible(totalMessages, this.state.visibleCount);
      }
      const startIndex = this.policyCall('cpo_hidden_count', [totalMessages, targetVisible]);


      this.state.hiddenCount = startIndex;
      this.state.visibleCount = targetVisible;

      const executed = this.browserEngine?.applyWindow(messages, targetVisible,
        this.config.offscreenRendering, this.config.evictPausedMedia);
      if(executed!==true){
        // Restore any prior hidden/evicted content; never continue applying
        // new optimizations through an unverified alternate implementation.
        this.unbindOptimizer();
        console.warn('CPO: Native window execution failed; restored the conversation.');
        return;
      }
      this.state.perf.lastWindowMs = Math.round(((typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now()) - started) * 10) / 10;

      this.ensureBanner(messages);
      this.updateBanner();

      if (this.state.moreBanner && this.state.moreBanner.parentNode) {
        this.setupAutoScroll();
      }
    }

    hideMessage(message) {
      if (message.classList.contains('cpo-hidden')) return;
      message.classList.add('cpo-hidden');
      this.preventImageLoading(message);
      if (this.config.evictPausedMedia) this.evictPlayback(message);
    }

    showMessage(message) {
      if (message.classList.contains('cpo-hidden')) {
        message.classList.remove('cpo-hidden');
        this.restoreImages(message);
        this.restorePlayback(message);
      }
      this.applyLazyLoading(message);
    }

    // The WeakMap is deliberately the only owner of removed attributes. Its
    // keys never keep a detached DOM node alive, and no URLs enter telemetry.
    isProtectedMediaSource(value) {
      return typeof value === 'string' && (/(?:^|[\s,])(?:blob:|data:|mediasource:)/i.test(value) || value.length > 8192);
    }

    stashSources(element, names) {
      const originals = this.mediaOriginals.get(element) || {};
      let changed = false;
      for (const name of names) {
        if (!element.hasAttribute(name)) continue;
        const value = element.getAttribute(name);
        // Never replace application-owned object URLs, nor retain enormous
        // inline payloads solely for the purpose of evicting them.
        if (!value || this.isProtectedMediaSource(value)) continue;
        originals[name] = value;
        changed = true;
      }
      if (!changed) return false;
      this.mediaOriginals.set(element, originals);
      this.trackSources(element);
      for (const name of names) {
        if (Object.prototype.hasOwnProperty.call(originals, name) &&
            element.getAttribute(name) === originals[name]) element.removeAttribute(name);
      }
      return true;
    }

    trackSources(element) {
      // Weak references avoid keeping detached conversation trees alive.
      if(typeof WeakRef!=='function')return;
      this.mediaJournal ||= new Set();
      this.mediaJournalKeys ||= new WeakMap();
      if(this.mediaJournalKeys.has(element))return;
      const ref=new WeakRef(element);
      this.mediaJournal.add(ref);this.mediaJournalKeys.set(element,ref);
      this.mediaJournalFinalizer?.register(element,ref,ref);
      if(!this.mediaJournalFinalizer && this.mediaJournal.size%256===0){
        for(const entry of this.mediaJournal)if(!entry.deref())this.mediaJournal.delete(entry);
      }
    }

    forgetSources(element) {
      this.mediaOriginals.delete(element);
      const ref=this.mediaJournalKeys?.get(element);
      if(ref){
        this.mediaJournal?.delete(ref);this.mediaJournalKeys.delete(element);
        this.mediaJournalFinalizer?.unregister(ref);
      }
    }

    restoreSources(element) {
      const originals = this.mediaOriginals.get(element);
      if (!originals) return false;
      // A new application source takes precedence. Keep the journal until
      // writes finish, so a failed restoration can still be recovered.
      if (['src', 'srcset'].some(name => element.hasAttribute(name) &&
          element.getAttribute(name)!==originals[name])) {
        this.forgetSources(element);
        return false;
      }
      for (const [name,value] of Object.entries(originals)){
        if(!element.hasAttribute(name))element.setAttribute(name,value);
      }
      this.forgetSources(element);
      this.mediaStats.restored++;
      return true;
    }

    restoreMediaJournal() {
      const entries=Array.from(this.mediaJournal||[]);
      if(this.browserEngine?.restoreJournal(entries)===true)return;
      // Last-resort platform rollback, not an alternative optimizer.
      // A WASM instance that trapped cannot perform its own recovery.
      for(const ref of entries){
        const element=ref.deref();
        if(!element){this.mediaJournal?.delete(ref);continue;}
        try{this.restoreSources(element);}catch(error){console.warn('CPO: Media restoration needs a page reload.',error);}
      }
    }

    preventImageLoading(element) {
      if(this.browserEngine?.media(element,0)==null)this.unbindOptimizer();
    }

    restoreImages(element) {
      if (this.browserEngine?.media(element, 1) != null) return;
      for (const img of element.querySelectorAll('img')) {
        const picture = img.closest?.('picture');
        const sources = picture && element.contains(picture) ? Array.from(picture.querySelectorAll('source')) : [];
        const group = [img, ...sources];
        const replaced = group.some(node => this.mediaOriginals.has(node) &&
          ['src', 'srcset'].some(name => node.hasAttribute(name)));
        if (replaced) {
          for (const node of group) this.forgetSources(node);
        } else {
          for (const source of sources) this.restoreSources(source);
          this.restoreSources(img);
        }
        // Recover any markup left by the previous optimizer implementation.
        if (img.hasAttribute('data-cpo-original-src')) {
          const original = img.getAttribute('data-cpo-original-src');
          if (original && !img.hasAttribute('src') && !img.hasAttribute('srcset')) img.setAttribute('src', original);
          img.removeAttribute('data-cpo-original-src');
        }
      }
    }

    evictPlayback(element) {
      if(this.browserEngine?.media(element,2)==null)this.unbindOptimizer();
    }

    restorePlayback(element) {
      if (this.browserEngine?.media(element, 3) != null) return;
      for (const media of element.querySelectorAll('video, audio')) {
        let changed = false;
        for (const source of media.querySelectorAll('source')) {
          changed = this.restoreSources(source) || changed;
        }
        changed = this.restoreSources(media) || changed;
        if (changed && media.paused === true && media.currentTime === 0 && !media.srcObject) {
          try { media.load(); } catch {}
        }
      }
    }

    applyLazyLoading(element) {
      const images = element.querySelectorAll('img');

      images.forEach((img) => {
        if (!img.hasAttribute('loading')) {
          img.setAttribute('loading', 'lazy');
        }
      });
    }

    ensureBanner(messages) {
      if (!this.state.container || !messages.length) return;

      if (!this.state.moreBanner) {
        this.state.moreBanner = this.createMoreBanner();
      }

      const firstVisibleMessage = messages.find((m) => {
        return !m.classList.contains('cpo-hidden') && this.state.container.contains(m);
      });

      try {
        if (firstVisibleMessage) {
          if (this.state.moreBanner.parentNode === this.state.container &&
              this.state.moreBanner.nextElementSibling === firstVisibleMessage) return;
          this.state.container.insertBefore(this.state.moreBanner, firstVisibleMessage);
        } else if (!this.state.moreBanner.parentNode) {
          this.state.container.appendChild(this.state.moreBanner);
        }
      } catch {
        try {
          this.state.container.appendChild(this.state.moreBanner);
        } catch {}
      }
    }

    setupAutoScroll() {
      if (!this.config.autoScroll || this.config.adaptiveBudget || !this.state.moreBanner) {
        if (this.state.observer) this.state.observer.disconnect();
        this.state.observer = null;
        return;
      }

      if (this.state.observer) return;
      if (typeof IntersectionObserver === 'undefined') return;

      const epoch=this.browserEngine?.contentControl(10);
      if(!epoch)return;
      this.state.observer = new IntersectionObserver(([entry]) => {
        if(!this.state.optimizerBound)return;
        const action=this.browserEngine?.contentControl(11,epoch,Number(!!entry?.isIntersecting)|(Number(this.state.hiddenCount>0)<<4));
        if(action==null){this.unbindOptimizer();return;}
        if(action&4){
            try{this.showOlderMessages();}
            finally{requestAnimationFrame(()=>{this.browserEngine?.contentControl(12,epoch);});}
        }
      }, {
        root: null,
        rootMargin: '0px 0px -45% 0px',
        threshold: 0
      });

      this.state.observer.observe(this.state.moreBanner);
    }

    refresh() {
      if (!this.extensionActive || !this.config.enabled) return;
      if (!this.nativeCore || !this.browserEngine?.exports) {
        if(this.state.optimizerBound)this.unbindOptimizer();
        return;
      }
      if (this.provider?.supportsOptimizer && !this.getCurrentSurface().optimizerEligible) {
        this.unbindOptimizer();
        return;
      }

      if(this.browserEngine.contentControl(3)!==1)return;

      try {
        // Refresh the list once, then reuse that exact result while selecting
        // its container. The old flow discarded the cache twice per refresh.
        this.clearMessageCache();
        this.setupContainer();
        const messages = this.getMessageNodes();

        this.state.lastMessageCount = messages.length;

        if (messages.length === 0) return;

        const desired = this.policyVisible(messages.length);

        if (!this.config.adaptiveBudget && (!this.state.visibleCount || this.state.visibleCount < desired)) {
          this.state.visibleCount = desired;
        }

        this.applyWindowing(messages);
      } catch(error) {
        console.warn('CPO: Native optimization failed; restoring conversation.',error);
        this.unbindOptimizer();
      } finally {
        this.browserEngine?.contentControl(4);
      }
    }

    toggle() {
      this.config.enabled = !this.config.enabled;
      this.saveConfig();

      if (this.config.enabled) {
        this.bindOptimizer();
      } else {
        this.unbindOptimizer();
      }
    }

    disable() {
      const fromDocument = typeof document !== 'undefined' && typeof document.querySelectorAll === 'function'
        ? Array.from(document.querySelectorAll('.cpo-hidden, .cpo-offscreen'))
        : [];
      const fromContainer = this.state.container && typeof this.state.container.querySelectorAll === 'function'
        ? Array.from(this.state.container.querySelectorAll('.cpo-hidden, .cpo-offscreen'))
        : [];
      const fromCache = Array.isArray(this._cachedMessages) ? this._cachedMessages : [];
      const messages = [...new Set([...fromDocument, ...fromContainer, ...fromCache])];

      const restored=this.browserEngine?.restoreWindow(messages)===true;
      if(!restored){
        // Required emergency primitive path if the native runtime itself
        // is missing or trapped. Never performs new optimization.
        for(const message of messages){
          try{this.restoreImages(message);this.restorePlayback(message);}
          catch(error){console.warn('CPO: Media restoration needs a page reload.',error);}
          finally{message.classList.remove('cpo-hidden','cpo-offscreen');}
        }
      }
      this.restoreMediaJournal();

      if (this.state.moreBanner) {
        try {
          if (this.state.moreBanner.parentNode) {
            this.state.moreBanner.parentNode.removeChild(this.state.moreBanner);
          }
        } catch (error) {
          console.warn('CPO: Error removing banner:', error);
        }

        this.state.moreBanner = null;
      }

      clearTimeout(this.refreshTimeout);
      this.refreshTimeout = null;
      if (this.state.observer) {
        this.state.observer.disconnect();
        this.state.observer = null;
      }

      if (this.state.mutationObserver) {
        this.state.mutationObserver.disconnect();
        this.state.mutationObserver = null;
      }

      this.state.hiddenCount = 0;
      this.state.visibleCount = 0;
      this.state.manualVisibleCount = 0;
      this.state.adaptiveTarget = 0;
      this.resourceSample = null;
      this.mediaStats = { imagesEvicted: 0, playbackEvicted: 0, restored: 0, estimatedImageBytes: 0 };
      this.clearMessageCache();
    }
  }

  if (typeof window !== 'undefined') {
    if (!window.ChatGPTOptimizerInstance && typeof window.document !== 'undefined') {
      window.ChatGPTOptimizerInstance = new ChatGPTOptimizer();
    }
  }

  function storageSyncGet(defaults) {
    return globalThis.CpoBrowserApi.invoke('syncGet',defaults);
  }

  function storageSyncSet(items) {
    return globalThis.CpoBrowserApi.invoke('syncSet',items);
  }

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = {
      ChatGPTOptimizer
    };
  }
})();
"####;
