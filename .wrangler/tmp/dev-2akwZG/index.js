var __defProp = Object.defineProperty;
var __name = (target, value) => __defProp(target, "name", { value, configurable: true });
var __export = (target, all) => {
  for (var name in all)
    __defProp(target, name, { get: all[name], enumerable: true });
};

// crates/worker/build/index.js
import { WorkerEntrypoint } from "cloudflare:workers";

// crates/worker/build/snippets/worker-7b14e0639c5cc14f/inline0.js
var abort;
var warned;
import("cloudflare:workers").then((m) => {
  abort = m.abortIsolate;
}, () => {
});
function abortIsolate(reason) {
  if (abort) return abort(reason);
  if (warned) return;
  warned = true;
  console.warn("abortIsolate() is not available, which needs workerd 1.20260429.1 or later: the aborted WebAssembly instance stays in place, and every later request to it will fail");
}
__name(abortIsolate, "abortIsolate");

// crates/worker/build/index_bg.js
import { tracing as tracing2 } from "cloudflare:workers";

// crates/worker/build/snippets/worker-sys-553cbe51cecca25d/inline0.js
var inline0_exports = {};
__export(inline0_exports, {
  isActiveSpan: () => isActiveSpan
});
import { tracing } from "cloudflare:workers";
function isActiveSpan(span) {
  try {
    return tracing.getActiveSpan() === span;
  } catch {
    return false;
  }
}
__name(isActiveSpan, "isActiveSpan");

// crates/worker/build/index_bg.js
import source wasmModule from "./07d4e090c4c29ac7790264e425b345436cf6ea47-index_bg.wasm";
var ContainerStartupOptions = class {
  static {
    __name(this, "ContainerStartupOptions");
  }
  __destroy_into_raw() {
    const ptr = this.__wbg_ptr;
    this.__wbg_ptr = 0;
    ContainerStartupOptionsFinalization.unregister(this);
    return ptr;
  }
  free() {
    const ptr = this.__destroy_into_raw();
    __wbg_call_guard();
    try {
      wasm.__wbg_containerstartupoptions_free(ptr, 0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @returns {boolean | undefined}
   */
  get enableInternet() {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.__wbg_get_containerstartupoptions_enableInternet(this.__wbg_ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret === 16777215 ? void 0 : ret !== 0;
  }
  /**
   * @returns {string[]}
   */
  get entrypoint() {
    try {
      const retptr = wasm.__wbindgen_add_to_stack_pointer(-16) >>> 0;
      __wbg_call_guard();
      try {
        wasm.__wbg_get_containerstartupoptions_entrypoint(retptr, this.__wbg_ptr);
      } catch (e) {
        __wbg_handle_catch(e);
      }
      var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
      var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
      var v1 = getArrayJsValueFromWasm0(r0, r1);
      wasm.__wbindgen_export4(r0, r1 * 4, 4);
      return v1;
    } finally {
      wasm.__wbindgen_add_to_stack_pointer(16);
    }
  }
  /**
   * @returns {Map<any, any>}
   */
  get env() {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.__wbg_get_containerstartupoptions_env(this.__wbg_ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
  /**
   * @param {boolean | null} [arg0]
   */
  set enableInternet(arg0) {
    __wbg_call_guard();
    try {
      wasm.__wbg_set_containerstartupoptions_enableInternet(this.__wbg_ptr, isLikeNone(arg0) ? 16777215 : arg0 ? 1 : 0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {string[]} arg0
   */
  set entrypoint(arg0) {
    const ptr0 = passArrayJsValueToWasm0(arg0, wasm.__wbindgen_export2);
    const len0 = WASM_VECTOR_LEN;
    __wbg_call_guard();
    try {
      wasm.__wbg_set_containerstartupoptions_entrypoint(this.__wbg_ptr, ptr0, len0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {Map<any, any>} arg0
   */
  set env(arg0) {
    __wbg_call_guard();
    try {
      wasm.__wbg_set_containerstartupoptions_env(this.__wbg_ptr, arg0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
};
if (Symbol.dispose) ContainerStartupOptions.prototype[Symbol.dispose] = ContainerStartupOptions.prototype.free;
var Hub = class {
  static {
    __name(this, "Hub");
  }
  __destroy_into_raw() {
    const ptr = this.__wbg_ptr;
    this.__wbg_ptr = 0;
    HubFinalization.unregister(this);
    return ptr;
  }
  free() {
    const ptr = this.__destroy_into_raw();
    __wbg_call_guard();
    try {
      wasm.__wbg_hub_free(ptr, 0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {Request} req
   * @returns {Promise<any>}
   */
  fetch(req) {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.hub_fetch(this.__wbg_ptr, req);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
  /**
   * @param {any} state
   * @param {any} env
   */
  constructor(state, env) {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.hub_new(state, env);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    this.__wbg_ptr = ret;
    HubFinalization.register(this, this.__wbg_ptr, this);
    return this;
  }
  /**
   * @param {WebSocket} ws
   * @param {number} code
   * @param {string} reason
   * @param {boolean} was_clean
   * @returns {Promise<any>}
   */
  webSocketClose(ws, code, reason, was_clean) {
    const val2 = +code;
    const val3 = +was_clean;
    const ptr0 = passStringToWasm0(reason, wasm.__wbindgen_export2, wasm.__wbindgen_export3);
    const len0 = WASM_VECTOR_LEN;
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.hub_webSocketClose(this.__wbg_ptr, ws, val2, ptr0, len0, val3);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
  /**
   * @param {WebSocket} ws
   * @param {any} error
   * @returns {Promise<any>}
   */
  webSocketError(ws, error) {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.hub_webSocketError(this.__wbg_ptr, ws, error);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
  /**
   * @param {WebSocket} ws
   * @param {any} message
   * @returns {Promise<any>}
   */
  webSocketMessage(ws, message) {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.hub_webSocketMessage(this.__wbg_ptr, ws, message);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
};
if (Symbol.dispose) Hub.prototype[Symbol.dispose] = Hub.prototype.free;
var IntoUnderlyingByteSource = class {
  static {
    __name(this, "IntoUnderlyingByteSource");
  }
  __destroy_into_raw() {
    const ptr = this.__wbg_ptr;
    this.__wbg_ptr = 0;
    IntoUnderlyingByteSourceFinalization.unregister(this);
    return ptr;
  }
  free() {
    const ptr = this.__destroy_into_raw();
    __wbg_call_guard();
    try {
      wasm.__wbg_intounderlyingbytesource_free(ptr, 0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @returns {number}
   */
  get autoAllocateChunkSize() {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.intounderlyingbytesource_autoAllocateChunkSize(this.__wbg_ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret >>> 0;
  }
  cancel() {
    const ptr = this.__destroy_into_raw();
    __wbg_call_guard();
    try {
      wasm.intounderlyingbytesource_cancel(ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {ReadableByteStreamController} controller
   * @returns {Promise<any>}
   */
  pull(controller) {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.intounderlyingbytesource_pull(this.__wbg_ptr, controller);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
  /**
   * @param {ReadableByteStreamController} controller
   */
  start(controller) {
    __wbg_call_guard();
    try {
      wasm.intounderlyingbytesource_start(this.__wbg_ptr, controller);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @returns {ReadableStreamType}
   */
  get type() {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.intounderlyingbytesource_type(this.__wbg_ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return __wbindgen_enum_ReadableStreamType[ret];
  }
};
if (Symbol.dispose) IntoUnderlyingByteSource.prototype[Symbol.dispose] = IntoUnderlyingByteSource.prototype.free;
var IntoUnderlyingSink = class {
  static {
    __name(this, "IntoUnderlyingSink");
  }
  __destroy_into_raw() {
    const ptr = this.__wbg_ptr;
    this.__wbg_ptr = 0;
    IntoUnderlyingSinkFinalization.unregister(this);
    return ptr;
  }
  free() {
    const ptr = this.__destroy_into_raw();
    __wbg_call_guard();
    try {
      wasm.__wbg_intounderlyingsink_free(ptr, 0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {any} reason
   * @returns {Promise<any>}
   */
  abort(reason) {
    const ptr = this.__destroy_into_raw();
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.intounderlyingsink_abort(ptr, reason);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
  /**
   * @returns {Promise<any>}
   */
  close() {
    const ptr = this.__destroy_into_raw();
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.intounderlyingsink_close(ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
  /**
   * @param {any} chunk
   * @returns {Promise<any>}
   */
  write(chunk) {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.intounderlyingsink_write(this.__wbg_ptr, chunk);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
};
if (Symbol.dispose) IntoUnderlyingSink.prototype[Symbol.dispose] = IntoUnderlyingSink.prototype.free;
var IntoUnderlyingSource = class {
  static {
    __name(this, "IntoUnderlyingSource");
  }
  __destroy_into_raw() {
    const ptr = this.__wbg_ptr;
    this.__wbg_ptr = 0;
    IntoUnderlyingSourceFinalization.unregister(this);
    return ptr;
  }
  free() {
    const ptr = this.__destroy_into_raw();
    __wbg_call_guard();
    try {
      wasm.__wbg_intounderlyingsource_free(ptr, 0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  cancel() {
    const ptr = this.__destroy_into_raw();
    __wbg_call_guard();
    try {
      wasm.intounderlyingsource_cancel(ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {ReadableStreamDefaultController} controller
   * @returns {Promise<any>}
   */
  pull(controller) {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.intounderlyingsource_pull(this.__wbg_ptr, controller);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret;
  }
};
if (Symbol.dispose) IntoUnderlyingSource.prototype[Symbol.dispose] = IntoUnderlyingSource.prototype.free;
var MinifyConfig = class {
  static {
    __name(this, "MinifyConfig");
  }
  __destroy_into_raw() {
    const ptr = this.__wbg_ptr;
    this.__wbg_ptr = 0;
    MinifyConfigFinalization.unregister(this);
    return ptr;
  }
  free() {
    const ptr = this.__destroy_into_raw();
    __wbg_call_guard();
    try {
      wasm.__wbg_minifyconfig_free(ptr, 0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @returns {boolean}
   */
  get css() {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.__wbg_get_minifyconfig_css(this.__wbg_ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret !== 0;
  }
  /**
   * @returns {boolean}
   */
  get html() {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.__wbg_get_minifyconfig_html(this.__wbg_ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret !== 0;
  }
  /**
   * @returns {boolean}
   */
  get js() {
    let ret;
    __wbg_call_guard();
    try {
      ret = wasm.__wbg_get_minifyconfig_js(this.__wbg_ptr);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    return ret !== 0;
  }
  /**
   * @param {boolean} arg0
   */
  set css(arg0) {
    __wbg_call_guard();
    try {
      wasm.__wbg_set_minifyconfig_css(this.__wbg_ptr, arg0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {boolean} arg0
   */
  set html(arg0) {
    __wbg_call_guard();
    try {
      wasm.__wbg_set_minifyconfig_html(this.__wbg_ptr, arg0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {boolean} arg0
   */
  set js(arg0) {
    __wbg_call_guard();
    try {
      wasm.__wbg_set_minifyconfig_js(this.__wbg_ptr, arg0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
};
if (Symbol.dispose) MinifyConfig.prototype[Symbol.dispose] = MinifyConfig.prototype.free;
var R2Range = class {
  static {
    __name(this, "R2Range");
  }
  __destroy_into_raw() {
    const ptr = this.__wbg_ptr;
    this.__wbg_ptr = 0;
    R2RangeFinalization.unregister(this);
    return ptr;
  }
  free() {
    const ptr = this.__destroy_into_raw();
    __wbg_call_guard();
    try {
      wasm.__wbg_r2range_free(ptr, 0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @returns {number | undefined}
   */
  get length() {
    try {
      const retptr = wasm.__wbindgen_add_to_stack_pointer(-16) >>> 0;
      __wbg_call_guard();
      try {
        wasm.__wbg_get_r2range_length(retptr, this.__wbg_ptr);
      } catch (e) {
        __wbg_handle_catch(e);
      }
      var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
      var r2 = getDataViewMemory0().getFloat64(retptr + 8 * 1, true);
      return r0 === 0 ? void 0 : r2;
    } finally {
      wasm.__wbindgen_add_to_stack_pointer(16);
    }
  }
  /**
   * @returns {number | undefined}
   */
  get offset() {
    try {
      const retptr = wasm.__wbindgen_add_to_stack_pointer(-16) >>> 0;
      __wbg_call_guard();
      try {
        wasm.__wbg_get_r2range_offset(retptr, this.__wbg_ptr);
      } catch (e) {
        __wbg_handle_catch(e);
      }
      var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
      var r2 = getDataViewMemory0().getFloat64(retptr + 8 * 1, true);
      return r0 === 0 ? void 0 : r2;
    } finally {
      wasm.__wbindgen_add_to_stack_pointer(16);
    }
  }
  /**
   * @returns {number | undefined}
   */
  get suffix() {
    try {
      const retptr = wasm.__wbindgen_add_to_stack_pointer(-16) >>> 0;
      __wbg_call_guard();
      try {
        wasm.__wbg_get_r2range_suffix(retptr, this.__wbg_ptr);
      } catch (e) {
        __wbg_handle_catch(e);
      }
      var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
      var r2 = getDataViewMemory0().getFloat64(retptr + 8 * 1, true);
      return r0 === 0 ? void 0 : r2;
    } finally {
      wasm.__wbindgen_add_to_stack_pointer(16);
    }
  }
  /**
   * @param {number | null} [arg0]
   */
  set length(arg0) {
    __wbg_call_guard();
    try {
      wasm.__wbg_set_r2range_length(this.__wbg_ptr, !isLikeNone(arg0), isLikeNone(arg0) ? 0 : arg0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {number | null} [arg0]
   */
  set offset(arg0) {
    __wbg_call_guard();
    try {
      wasm.__wbg_set_r2range_offset(this.__wbg_ptr, !isLikeNone(arg0), isLikeNone(arg0) ? 0 : arg0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
  /**
   * @param {number | null} [arg0]
   */
  set suffix(arg0) {
    __wbg_call_guard();
    try {
      wasm.__wbg_set_r2range_suffix(this.__wbg_ptr, !isLikeNone(arg0), isLikeNone(arg0) ? 0 : arg0);
    } catch (e) {
      __wbg_handle_catch(e);
    }
  }
};
if (Symbol.dispose) R2Range.prototype[Symbol.dispose] = R2Range.prototype.free;
function fetch(req, env, ctx) {
  let ret;
  __wbg_call_guard();
  try {
    ret = wasm.fetch(req, env, ctx);
  } catch (e) {
    __wbg_handle_catch(e);
  }
  return ret;
}
__name(fetch, "fetch");
function __wbg_get_imports() {
  const import0 = {
    __proto__: null,
    __wbg_Error_02b8ce375795f720: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = Error(getStringFromWasm0(arg0, arg1));
      return ret;
    }, "__wbg_Error_02b8ce375795f720"),
    __wbg_String_8564e559799eccda: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = String(arg1);
      const ptr1 = passStringToWasm0(ret, wasm.__wbindgen_export2, wasm.__wbindgen_export3);
      const len1 = WASM_VECTOR_LEN;
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 1, len1, true);
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, ptr1, true);
    }, "__wbg_String_8564e559799eccda"),
    __wbg___wbindgen_boolean_get_7667a6a5929bff55: /* @__PURE__ */ __name(function(arg0) {
      const v = arg0;
      const ret = typeof v === "boolean" ? v : void 0;
      return isLikeNone(ret) ? 16777215 : ret ? 1 : 0;
    }, "__wbg___wbindgen_boolean_get_7667a6a5929bff55"),
    __wbg___wbindgen_debug_string_ad5ded44070a42e5: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = debugString(arg1);
      const ptr1 = passStringToWasm0(ret, wasm.__wbindgen_export2, wasm.__wbindgen_export3);
      const len1 = WASM_VECTOR_LEN;
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 1, len1, true);
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, ptr1, true);
    }, "__wbg___wbindgen_debug_string_ad5ded44070a42e5"),
    __wbg___wbindgen_in_0106b6095ecd49ed: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg0 in arg1;
      return ret;
    }, "__wbg___wbindgen_in_0106b6095ecd49ed"),
    __wbg___wbindgen_is_function_93e4d34929e77742: /* @__PURE__ */ __name(function(arg0) {
      const ret = typeof arg0 === "function";
      return ret;
    }, "__wbg___wbindgen_is_function_93e4d34929e77742"),
    __wbg___wbindgen_is_null_fd4dbb75614cd67b: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0 === null;
      return ret;
    }, "__wbg___wbindgen_is_null_fd4dbb75614cd67b"),
    __wbg___wbindgen_is_null_or_undefined_ae9d425ef0601443: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0 == null;
      return ret;
    }, "__wbg___wbindgen_is_null_or_undefined_ae9d425ef0601443"),
    __wbg___wbindgen_is_object_ed9799f5886d009e: /* @__PURE__ */ __name(function(arg0) {
      const val = arg0;
      const ret = typeof val === "object" && val !== null;
      return ret;
    }, "__wbg___wbindgen_is_object_ed9799f5886d009e"),
    __wbg___wbindgen_is_undefined_0f0b54445780118d: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0 === void 0;
      return ret;
    }, "__wbg___wbindgen_is_undefined_0f0b54445780118d"),
    __wbg___wbindgen_jsval_loose_eq_8058a41db59058e6: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg0 == arg1;
      return ret;
    }, "__wbg___wbindgen_jsval_loose_eq_8058a41db59058e6"),
    __wbg___wbindgen_number_get_07fa39051e7de697: /* @__PURE__ */ __name(function(arg0, arg1) {
      const obj = arg1;
      const ret = typeof obj === "number" ? obj : void 0;
      getDataViewMemory0().setFloat64((arg0 >>> 0) + 8 * 1, isLikeNone(ret) ? 0 : ret, true);
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, !isLikeNone(ret), true);
    }, "__wbg___wbindgen_number_get_07fa39051e7de697"),
    __wbg___wbindgen_rethrow_a0e796669af9dabd: /* @__PURE__ */ __name(function(arg0) {
      throw new WebAssembly.Exception(__wbindgen_wrapped_jstag, [arg0]);
    }, "__wbg___wbindgen_rethrow_a0e796669af9dabd"),
    __wbg___wbindgen_string_get_034cf9622094c65b: /* @__PURE__ */ __name(function(arg0, arg1) {
      const obj = arg1;
      const ret = typeof obj === "string" ? obj : void 0;
      var ptr1 = isLikeNone(ret) ? 0 : passStringToWasm0(ret, wasm.__wbindgen_export2, wasm.__wbindgen_export3);
      var len1 = WASM_VECTOR_LEN;
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 1, len1, true);
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, ptr1, true);
    }, "__wbg___wbindgen_string_get_034cf9622094c65b"),
    __wbg___wbindgen_throw_5fdf39e2e70b75b3: /* @__PURE__ */ __name(function(arg0, arg1) {
      throw new WebAssembly.Exception(__wbindgen_wrapped_jstag, [new Error(getStringFromWasm0(arg0, arg1))]);
    }, "__wbg___wbindgen_throw_5fdf39e2e70b75b3"),
    __wbg__wbg_cb_unref_ab6f575739c988e0: /* @__PURE__ */ __name(function(arg0) {
      arg0._wbg_cb_unref();
    }, "__wbg__wbg_cb_unref_ab6f575739c988e0"),
    __wbg_abortIsolate_35360bb10df6ba57: /* @__PURE__ */ __name(function(arg0, arg1) {
      abortIsolate(getStringFromWasm0(arg0, arg1));
    }, "__wbg_abortIsolate_35360bb10df6ba57"),
    __wbg_acceptWebSocket_3d42739a2fccc608: /* @__PURE__ */ __name(function(arg0, arg1) {
      arg0.acceptWebSocket(arg1);
    }, "__wbg_acceptWebSocket_3d42739a2fccc608"),
    __wbg_arrayBuffer_1db7e1801f0f7407: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.arrayBuffer();
      return ret;
    }, "__wbg_arrayBuffer_1db7e1801f0f7407"),
    __wbg_arrayBuffer_7bc1e268aed650a1: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.arrayBuffer();
      return ret;
    }, "__wbg_arrayBuffer_7bc1e268aed650a1"),
    __wbg_blockConcurrencyWhile_f11af4ba08659d47: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg0.blockConcurrencyWhile(arg1);
      return ret;
    }, "__wbg_blockConcurrencyWhile_f11af4ba08659d47"),
    __wbg_body_93dce547d46c836d: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.body;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_body_93dce547d46c836d"),
    __wbg_buffer_bf568ceefb878e94: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.buffer;
      return ret;
    }, "__wbg_buffer_bf568ceefb878e94"),
    __wbg_byobRequest_c47ba315a64a5e53: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.byobRequest;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_byobRequest_c47ba315a64a5e53"),
    __wbg_byteLength_304617f9f807f228: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.byteLength;
      return ret;
    }, "__wbg_byteLength_304617f9f807f228"),
    __wbg_byteOffset_4a857a9f6b28f0a1: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.byteOffset;
      return ret;
    }, "__wbg_byteOffset_4a857a9f6b28f0a1"),
    __wbg_call_7d3ce3f94da3e920: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      const ret = arg0.call(arg1, arg2);
      return ret;
    }, "__wbg_call_7d3ce3f94da3e920"),
    __wbg_cause_fb885f7382c5a7ce: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.cause;
      return ret;
    }, "__wbg_cause_fb885f7382c5a7ce"),
    __wbg_cf_28db839feb68b2b8: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.cf;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_cf_28db839feb68b2b8"),
    __wbg_cf_3bce293f6436a44f: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.cf;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_cf_3bce293f6436a44f"),
    __wbg_close_968c647fa1211502: /* @__PURE__ */ __name(function(arg0, arg1, arg2, arg3) {
      arg0.close(arg1, getStringFromWasm0(arg2, arg3));
    }, "__wbg_close_968c647fa1211502"),
    __wbg_close_cb0539992668a31b: /* @__PURE__ */ __name(function(arg0) {
      arg0.close();
    }, "__wbg_close_cb0539992668a31b"),
    __wbg_close_d05def0a38bd6dc7: /* @__PURE__ */ __name(function(arg0) {
      arg0.close();
    }, "__wbg_close_d05def0a38bd6dc7"),
    __wbg_close_e1169689bf95f1dd: /* @__PURE__ */ __name(function(arg0) {
      arg0.close();
    }, "__wbg_close_e1169689bf95f1dd"),
    __wbg_constructor_3a8d834055305d57: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.constructor;
      return ret;
    }, "__wbg_constructor_3a8d834055305d57"),
    __wbg_crypto_cebcac6294498d45: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.crypto;
      return ret;
    }, "__wbg_crypto_cebcac6294498d45"),
    __wbg_debug_3d9b16531ba6c68f: /* @__PURE__ */ __name(function(arg0) {
      console.debug(arg0);
    }, "__wbg_debug_3d9b16531ba6c68f"),
    __wbg_delete_d2fd8d99d44f1372: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      arg0.delete(getStringFromWasm0(arg1, arg2));
    }, "__wbg_delete_d2fd8d99d44f1372"),
    __wbg_deserializeAttachment_d8864ab5416209b0: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.deserializeAttachment();
      return ret;
    }, "__wbg_deserializeAttachment_d8864ab5416209b0"),
    __wbg_done_21a969b4bf5772fb: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.done;
      return ret;
    }, "__wbg_done_21a969b4bf5772fb"),
    __wbg_enqueue_d0f1ff87519a94ec: /* @__PURE__ */ __name(function(arg0, arg1) {
      arg0.enqueue(arg1);
    }, "__wbg_enqueue_d0f1ff87519a94ec"),
    __wbg_error_73905380a1fcfef9: /* @__PURE__ */ __name(function(arg0) {
      console.error(arg0);
    }, "__wbg_error_73905380a1fcfef9"),
    __wbg_error_ba36db880a892e3c: /* @__PURE__ */ __name(function(arg0, arg1) {
      console.error(arg0, arg1);
    }, "__wbg_error_ba36db880a892e3c"),
    __wbg_exec_a059a1ab2f04bc03: /* @__PURE__ */ __name(function(arg0, arg1, arg2, arg3) {
      const ret = arg0.exec(getStringFromWasm0(arg1, arg2), ...arg3);
      return ret;
    }, "__wbg_exec_a059a1ab2f04bc03"),
    __wbg_fetch_17f70bfe5092c205: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      const ret = arg0.fetch(arg1, arg2);
      return ret;
    }, "__wbg_fetch_17f70bfe5092c205"),
    __wbg_fetch_c11bb60c299bb5d8: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg0.fetch(arg1);
      return ret;
    }, "__wbg_fetch_c11bb60c299bb5d8"),
    __wbg_fetch_d7e71202bb972fb2: /* @__PURE__ */ __name(function(arg0, arg1, arg2, arg3) {
      const ret = arg0.fetch(getStringFromWasm0(arg1, arg2), arg3);
      return ret;
    }, "__wbg_fetch_d7e71202bb972fb2"),
    __wbg_from_f741e2e8467abdf2: /* @__PURE__ */ __name(function(arg0) {
      const ret = Array.from(arg0);
      return ret;
    }, "__wbg_from_f741e2e8467abdf2"),
    __wbg_getActiveSpan_0f002ff7ecc99049: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.getActiveSpan();
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_getActiveSpan_0f002ff7ecc99049"),
    __wbg_getByName_51e0d0ea3295c3fe: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      const ret = arg0.getByName(getStringFromWasm0(arg1, arg2));
      return ret;
    }, "__wbg_getByName_51e0d0ea3295c3fe"),
    __wbg_getRandomValues_103b600c80bab322: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      const ret = arg0.getRandomValues(getArrayU8FromWasm0(arg1, arg2));
      return ret;
    }, "__wbg_getRandomValues_103b600c80bab322"),
    __wbg_getWebSockets_1b3fca59f3746431: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg1.getWebSockets();
      const ptr1 = passArrayJsValueToWasm0(ret, wasm.__wbindgen_export2);
      const len1 = WASM_VECTOR_LEN;
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 1, len1, true);
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, ptr1, true);
    }, "__wbg_getWebSockets_1b3fca59f3746431"),
    __wbg_get_1f9d3b9b9d64206c: /* @__PURE__ */ __name(function(arg0, arg1, arg2, arg3) {
      const ret = arg1.get(getStringFromWasm0(arg2, arg3));
      var ptr1 = isLikeNone(ret) ? 0 : passStringToWasm0(ret, wasm.__wbindgen_export2, wasm.__wbindgen_export3);
      var len1 = WASM_VECTOR_LEN;
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 1, len1, true);
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, ptr1, true);
    }, "__wbg_get_1f9d3b9b9d64206c"),
    __wbg_get_3cff25fa59904b7a: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg0[arg1 >>> 0];
      return ret;
    }, "__wbg_get_3cff25fa59904b7a"),
    __wbg_get_3e5366e6dcd660a8: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = Reflect.get(arg0, arg1 >>> 0);
      return ret;
    }, "__wbg_get_3e5366e6dcd660a8"),
    __wbg_get_ba1ba37311d02a20: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = Reflect.get(arg0, arg1);
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_get_ba1ba37311d02a20"),
    __wbg_get_ce7b8250a72cbec9: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = Reflect.get(arg0, arg1);
      return ret;
    }, "__wbg_get_ce7b8250a72cbec9"),
    __wbg_get_with_ref_key_fc601247060b7204: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg0[arg1];
      return ret;
    }, "__wbg_get_with_ref_key_fc601247060b7204"),
    __wbg_headers_1b47cc073c3fa3db: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.headers;
      return ret;
    }, "__wbg_headers_1b47cc073c3fa3db"),
    __wbg_headers_e4c8f5a5ab82661a: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.headers;
      return ret;
    }, "__wbg_headers_e4c8f5a5ab82661a"),
    __wbg_importKey_f6f0d094b05fbb29: /* @__PURE__ */ __name(function(arg0, arg1, arg2, arg3, arg4, arg5, arg6) {
      const ret = arg0.importKey(getStringFromWasm0(arg1, arg2), arg3, arg4, arg5 !== 0, arg6);
      return ret;
    }, "__wbg_importKey_f6f0d094b05fbb29"),
    __wbg_instanceof_ArrayBuffer_401a52be8adfc044: /* @__PURE__ */ __name(function(arg0) {
      let result;
      try {
        result = arg0 instanceof ArrayBuffer;
      } catch (_) {
        result = false;
      }
      const ret = result;
      return ret;
    }, "__wbg_instanceof_ArrayBuffer_401a52be8adfc044"),
    __wbg_instanceof_CryptoKey_c3308e27d3dfe05c: /* @__PURE__ */ __name(function(arg0) {
      let result;
      try {
        result = arg0 instanceof CryptoKey;
      } catch (_) {
        result = false;
      }
      const ret = result;
      return ret;
    }, "__wbg_instanceof_CryptoKey_c3308e27d3dfe05c"),
    __wbg_instanceof_Error_68cb8afd56594d3a: /* @__PURE__ */ __name(function(arg0) {
      let result;
      try {
        result = arg0 instanceof Error;
      } catch (_) {
        result = false;
      }
      const ret = result;
      return ret;
    }, "__wbg_instanceof_Error_68cb8afd56594d3a"),
    __wbg_instanceof_Response_4cd9624ee3e2b93d: /* @__PURE__ */ __name(function(arg0) {
      let result;
      try {
        result = arg0 instanceof Response;
      } catch (_) {
        result = false;
      }
      const ret = result;
      return ret;
    }, "__wbg_instanceof_Response_4cd9624ee3e2b93d"),
    __wbg_instanceof_Uint8Array_12e63a09294277d5: /* @__PURE__ */ __name(function(arg0) {
      let result;
      try {
        result = arg0 instanceof Uint8Array;
      } catch (_) {
        result = false;
      }
      const ret = result;
      return ret;
    }, "__wbg_instanceof_Uint8Array_12e63a09294277d5"),
    __wbg_instanceof_WorkerGlobalScope_283d71a4644f046f: /* @__PURE__ */ __name(function(arg0) {
      let result;
      try {
        result = arg0 instanceof WorkerGlobalScope;
      } catch (_) {
        result = false;
      }
      const ret = result;
      return ret;
    }, "__wbg_instanceof_WorkerGlobalScope_283d71a4644f046f"),
    __wbg_isSafeInteger_8b0b3a47d09f29c7: /* @__PURE__ */ __name(function(arg0) {
      const ret = Number.isSafeInteger(arg0);
      return ret;
    }, "__wbg_isSafeInteger_8b0b3a47d09f29c7"),
    __wbg_is_899f46168e409645: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = Object.is(arg0, arg1);
      return ret;
    }, "__wbg_is_899f46168e409645"),
    __wbg_keys_6e7d2d6368fc9634: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.keys();
      return ret;
    }, "__wbg_keys_6e7d2d6368fc9634"),
    __wbg_length_3ab5ad809ab3438d: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.length;
      return ret;
    }, "__wbg_length_3ab5ad809ab3438d"),
    __wbg_length_6113f018ede03ea4: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.length;
      return ret;
    }, "__wbg_length_6113f018ede03ea4"),
    __wbg_message_26a5ff4efdfa13dc: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.message;
      return ret;
    }, "__wbg_message_26a5ff4efdfa13dc"),
    __wbg_method_074126a190e0f769: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg1.method;
      const ptr1 = passStringToWasm0(ret, wasm.__wbindgen_export2, wasm.__wbindgen_export3);
      const len1 = WASM_VECTOR_LEN;
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 1, len1, true);
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, ptr1, true);
    }, "__wbg_method_074126a190e0f769"),
    __wbg_name_3f2c3d37193adc56: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.name;
      return ret;
    }, "__wbg_name_3f2c3d37193adc56"),
    __wbg_name_ebe96167709acb52: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.name;
      return ret;
    }, "__wbg_name_ebe96167709acb52"),
    __wbg_new_057435f404eef6c3: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = new Error(getStringFromWasm0(arg0, arg1));
      return ret;
    }, "__wbg_new_057435f404eef6c3"),
    __wbg_new_0cc5b9cececddb3e: /* @__PURE__ */ __name(function() {
      const ret = new Headers();
      return ret;
    }, "__wbg_new_0cc5b9cececddb3e"),
    __wbg_new_1413ccf84b1e10d6: /* @__PURE__ */ __name(function() {
      const ret = new WebSocketPair();
      return ret;
    }, "__wbg_new_1413ccf84b1e10d6"),
    __wbg_new_5171a2fe04949f0c: /* @__PURE__ */ __name(function(arg0) {
      const ret = new Uint8Array(arg0);
      return ret;
    }, "__wbg_new_5171a2fe04949f0c"),
    __wbg_new_5c129466051b228f: /* @__PURE__ */ __name(function() {
      const ret = new Object();
      return ret;
    }, "__wbg_new_5c129466051b228f"),
    __wbg_new_60348465cee0d6ac: /* @__PURE__ */ __name(function() {
      const ret = new Array();
      return ret;
    }, "__wbg_new_60348465cee0d6ac"),
    __wbg_new_from_slice_1abb9b1d00a936ce: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = new Uint8Array(getArrayU8FromWasm0(arg0, arg1));
      return ret;
    }, "__wbg_new_from_slice_1abb9b1d00a936ce"),
    __wbg_new_typed_5626f04d075a71c3: /* @__PURE__ */ __name(function(arg0, arg1) {
      try {
        var state0 = { a: arg0, b: arg1 };
        var cb0 = /* @__PURE__ */ __name((arg02, arg12) => {
          const a = state0.a;
          state0.a = 0;
          try {
            return __wasm_bindgen_func_elem_1186(a, state0.b, arg02, arg12);
          } finally {
            state0.a = a;
          }
        }, "cb0");
        const ret = new Promise(cb0);
        return ret;
      } finally {
        state0.a = 0;
      }
    }, "__wbg_new_typed_5626f04d075a71c3"),
    __wbg_new_with_byte_offset_and_length_9b4db171a26606f7: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      const ret = new Uint8Array(arg0, arg1 >>> 0, arg2 >>> 0);
      return ret;
    }, "__wbg_new_with_byte_offset_and_length_9b4db171a26606f7"),
    __wbg_new_with_length_42af8354baf50688: /* @__PURE__ */ __name(function(arg0) {
      const ret = new Uint8Array(arg0 >>> 0);
      return ret;
    }, "__wbg_new_with_length_42af8354baf50688"),
    __wbg_new_with_opt_buffer_source_and_init_7e667578d6dd9489: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = new Response(arg0, arg1);
      return ret;
    }, "__wbg_new_with_opt_buffer_source_and_init_7e667578d6dd9489"),
    __wbg_new_with_opt_readable_stream_and_init_875ca91a73f54c2b: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = new Response(arg0, arg1);
      return ret;
    }, "__wbg_new_with_opt_readable_stream_and_init_875ca91a73f54c2b"),
    __wbg_new_with_opt_readable_stream_ee1ec0cb1cf40214: /* @__PURE__ */ __name(function(arg0) {
      const ret = new Response(arg0);
      return ret;
    }, "__wbg_new_with_opt_readable_stream_ee1ec0cb1cf40214"),
    __wbg_new_with_opt_str_and_init_2c6038c4ff3236e2: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      const ret = new Response(arg0 === 0 ? void 0 : getStringFromWasm0(arg0, arg1), arg2);
      return ret;
    }, "__wbg_new_with_opt_str_and_init_2c6038c4ff3236e2"),
    __wbg_new_with_request_0c68b1d0a6c8a7e5: /* @__PURE__ */ __name(function(arg0) {
      const ret = new Request(arg0);
      return ret;
    }, "__wbg_new_with_request_0c68b1d0a6c8a7e5"),
    __wbg_next_36e14f37bad54402: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.next();
      return ret;
    }, "__wbg_next_36e14f37bad54402"),
    __wbg_now_a59dd7a18b7754ac: /* @__PURE__ */ __name(function() {
      const ret = Date.now();
      return ret;
    }, "__wbg_now_a59dd7a18b7754ac"),
    __wbg_of_ed8a4961ac8ae579: /* @__PURE__ */ __name(function(arg0) {
      const ret = Array.of(arg0);
      return ret;
    }, "__wbg_of_ed8a4961ac8ae579"),
    __wbg_parse_72766c202c216f8e: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = JSON.parse(getStringFromWasm0(arg0, arg1));
      return ret;
    }, "__wbg_parse_72766c202c216f8e"),
    __wbg_prototypesetcall_b166d12b7c89fd45: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      Uint8Array.prototype.set.call(getArrayU8FromWasm0(arg0, arg1), arg2);
    }, "__wbg_prototypesetcall_b166d12b7c89fd45"),
    __wbg_push_8026389f4b07dd0c: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg0.push(arg1);
      return ret;
    }, "__wbg_push_8026389f4b07dd0c"),
    __wbg_queueMicrotask_9e73c5a742105aee: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.queueMicrotask;
      return ret;
    }, "__wbg_queueMicrotask_9e73c5a742105aee"),
    __wbg_queueMicrotask_b2213c44829576f6: /* @__PURE__ */ __name(function(arg0) {
      queueMicrotask(arg0);
    }, "__wbg_queueMicrotask_b2213c44829576f6"),
    __wbg_raw_76e48a62a2c33ef0: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.raw();
      return ret;
    }, "__wbg_raw_76e48a62a2c33ef0"),
    __wbg_resolve_d51a0e2292cabc19: /* @__PURE__ */ __name(function(arg0) {
      const ret = Promise.resolve(arg0);
      return ret;
    }, "__wbg_resolve_d51a0e2292cabc19"),
    __wbg_respond_f6b04c3de6219150: /* @__PURE__ */ __name(function(arg0, arg1) {
      arg0.respond(arg1 >>> 0);
    }, "__wbg_respond_f6b04c3de6219150"),
    __wbg_rowsWritten_bea1874e46aa9dc1: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.rowsWritten;
      return ret;
    }, "__wbg_rowsWritten_bea1874e46aa9dc1"),
    __wbg_send_c8d80a5e64c2c7a4: /* @__PURE__ */ __name(function(arg0, arg1) {
      arg0.send(arg1);
    }, "__wbg_send_c8d80a5e64c2c7a4"),
    __wbg_serializeAttachment_52b31ff437584103: /* @__PURE__ */ __name(function(arg0, arg1) {
      arg0.serializeAttachment(arg1);
    }, "__wbg_serializeAttachment_52b31ff437584103"),
    __wbg_set_050c4ab88a7f22d7: /* @__PURE__ */ __name(function(arg0, arg1, arg2, arg3, arg4) {
      arg0.set(getStringFromWasm0(arg1, arg2), getStringFromWasm0(arg3, arg4));
    }, "__wbg_set_050c4ab88a7f22d7"),
    __wbg_set_5012e78bd1a6c33b: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      const ret = Reflect.set(arg0, arg1, arg2);
      return ret;
    }, "__wbg_set_5012e78bd1a6c33b"),
    __wbg_set_a98a859696168913: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      arg0.set(getArrayU8FromWasm0(arg1, arg2));
    }, "__wbg_set_a98a859696168913"),
    __wbg_set_e4b9a833d288759a: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      arg0[arg1] = arg2;
    }, "__wbg_set_e4b9a833d288759a"),
    __wbg_set_headers_56be9c42241e321a: /* @__PURE__ */ __name(function(arg0, arg1) {
      arg0.headers = arg1;
    }, "__wbg_set_headers_56be9c42241e321a"),
    __wbg_set_signal_15faecfbcfd9a835: /* @__PURE__ */ __name(function(arg0, arg1) {
      arg0.signal = arg1;
    }, "__wbg_set_signal_15faecfbcfd9a835"),
    __wbg_set_status_b27f2971541194b2: /* @__PURE__ */ __name(function(arg0, arg1) {
      arg0.status = arg1;
    }, "__wbg_set_status_b27f2971541194b2"),
    __wbg_sql_0bfd46cfbf8f8cdc: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.sql;
      return ret;
    }, "__wbg_sql_0bfd46cfbf8f8cdc"),
    __wbg_static_accessor_GLOBAL_47606f218b307e03: /* @__PURE__ */ __name(function() {
      const ret = typeof global === "undefined" ? void 0 : global;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_static_accessor_GLOBAL_47606f218b307e03"),
    __wbg_static_accessor_GLOBAL_THIS_22ac21ed1560b23a: /* @__PURE__ */ __name(function() {
      const ret = typeof globalThis === "undefined" ? void 0 : globalThis;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_static_accessor_GLOBAL_THIS_22ac21ed1560b23a"),
    __wbg_static_accessor_SELF_b39968026d1b6fb3: /* @__PURE__ */ __name(function() {
      const ret = typeof self === "undefined" ? void 0 : self;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_static_accessor_SELF_b39968026d1b6fb3"),
    __wbg_static_accessor_TRACING_e5c7483c39dd79dc: /* @__PURE__ */ __name(function() {
      const ret = tracing2;
      return ret;
    }, "__wbg_static_accessor_TRACING_e5c7483c39dd79dc"),
    __wbg_static_accessor_WINDOW_f2f01d66551f7b80: /* @__PURE__ */ __name(function() {
      const ret = typeof window === "undefined" ? void 0 : window;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_static_accessor_WINDOW_f2f01d66551f7b80"),
    __wbg_status_36452c7918267bb2: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.status;
      return ret;
    }, "__wbg_status_36452c7918267bb2"),
    __wbg_storage_58066762be82f550: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.storage;
      return ret;
    }, "__wbg_storage_58066762be82f550"),
    __wbg_subtle_e6ad24c5cef0603e: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.subtle;
      return ret;
    }, "__wbg_subtle_e6ad24c5cef0603e"),
    __wbg_text_ccdd9d73b56ac220: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.text();
      return ret;
    }, "__wbg_text_ccdd9d73b56ac220"),
    __wbg_then_422d77e2c6507bf1: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      const ret = arg0.then(arg1, arg2);
      return ret;
    }, "__wbg_then_422d77e2c6507bf1"),
    __wbg_then_b17062cf4c443ea4: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg0.then(arg1);
      return ret;
    }, "__wbg_then_b17062cf4c443ea4"),
    __wbg_toString_4c04d2366c4d6066: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.toString();
      return ret;
    }, "__wbg_toString_4c04d2366c4d6066"),
    __wbg_url_ebcbebac4d25705c: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = arg1.url;
      const ptr1 = passStringToWasm0(ret, wasm.__wbindgen_export2, wasm.__wbindgen_export3);
      const len1 = WASM_VECTOR_LEN;
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 1, len1, true);
      getDataViewMemory0().setInt32((arg0 >>> 0) + 4 * 0, ptr1, true);
    }, "__wbg_url_ebcbebac4d25705c"),
    __wbg_value_f345d42ca4540d36: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.value;
      return ret;
    }, "__wbg_value_f345d42ca4540d36"),
    __wbg_verify_be0e5b6c2dcf2a30: /* @__PURE__ */ __name(function(arg0, arg1, arg2, arg3, arg4, arg5, arg6, arg7) {
      const ret = arg0.verify(getStringFromWasm0(arg1, arg2), arg3, getArrayU8FromWasm0(arg4, arg5), getArrayU8FromWasm0(arg6, arg7));
      return ret;
    }, "__wbg_verify_be0e5b6c2dcf2a30"),
    __wbg_view_af3b38f832cfe0dd: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.view;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_view_af3b38f832cfe0dd"),
    __wbg_warn_cf705b0450b1954e: /* @__PURE__ */ __name(function(arg0) {
      console.warn(arg0);
    }, "__wbg_warn_cf705b0450b1954e"),
    __wbg_webSocket_31baae5683890f29: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0.webSocket;
      return isLikeNone(ret) ? 0 : addToExternrefTable0(ret);
    }, "__wbg_webSocket_31baae5683890f29"),
    __wbg_withActiveSpan_6691dc167e7ae43f: /* @__PURE__ */ __name(function(arg0, arg1, arg2) {
      arg0.withActiveSpan(arg1, arg2);
    }, "__wbg_withActiveSpan_6691dc167e7ae43f"),
    __wbindgen_generic_0000000000000001: /* @__PURE__ */ __name(function(arg0, arg1) {
      var state0 = { a: arg0, b: arg1 };
      var cb0 = /* @__PURE__ */ __name(() => {
        const a = state0.a;
        state0.a = 0;
        try {
          return __wasm_bindgen_func_elem_413(a, state0.b);
        } finally {
          state0.a = a;
        }
      }, "cb0");
      cb0._wbg_cb_unref = () => state0.a = 0;
      const ret = cb0;
      return ret;
    }, "__wbindgen_generic_0000000000000001"),
    __wbindgen_generic_0000000000000002: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = makeMutClosure(arg0, arg1, __wasm_bindgen_func_elem_1151);
      return ret;
    }, "__wbindgen_generic_0000000000000002"),
    __wbindgen_generic_0000000000000003: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = makeMutClosure(arg0, arg1, __wasm_bindgen_func_elem_410);
      return ret;
    }, "__wbindgen_generic_0000000000000003"),
    __wbindgen_generic_0000000000000004: /* @__PURE__ */ __name(function(arg0) {
      const ret = arg0;
      return ret;
    }, "__wbindgen_generic_0000000000000004"),
    __wbindgen_generic_0000000000000005: /* @__PURE__ */ __name(function(arg0, arg1) {
      const ret = getStringFromWasm0(arg0, arg1);
      return ret;
    }, "__wbindgen_generic_0000000000000005"),
    __wbindgen_init_externref_table: /* @__PURE__ */ __name(function() {
      const table = wasm.__wbindgen_externrefs;
      table.set(0, void 0);
      table.set(1024, void 0);
      table.set(1025, null);
      table.set(1026, true);
      table.set(1027, false);
    }, "__wbindgen_init_externref_table"),
    __wbindgen_jstag: WebAssembly.JSTag,
    __wbindgen_rethrow_critical: /* @__PURE__ */ __name(function(cause) {
      throw new Error("Critical error", { cause });
    }, "__wbindgen_rethrow_critical")
  };
  return {
    __proto__: null,
    "./index_bg.js": import0,
    "./snippets/worker-sys-553cbe51cecca25d/inline0.js": inline0_exports
  };
}
__name(__wbg_get_imports, "__wbg_get_imports");
var __wbindgen_wrapped_jstag = new WebAssembly.Tag({ parameters: ["externref"] });
var __wbg_terminated_addr;
var __wbg_called_abort = false;
function __wbg_call_abort_hook() {
  __wbg_called_abort = true;
  try {
    const idx = getInt32ArrayMemory0()[wasm.__abort_handler.value / 4];
    if (idx) wasm.__wbindgen_export.get(idx)();
  } catch (_) {
  }
}
__name(__wbg_call_abort_hook, "__wbg_call_abort_hook");
function __wbg_handle_catch(e) {
  if (e instanceof WebAssembly.Exception && e.is(__wbindgen_wrapped_jstag)) {
    throw e.getArg(__wbindgen_wrapped_jstag, 0);
  }
  getInt32ArrayMemory0()[__wbg_terminated_addr] = 1;
  __wbg_call_abort_hook();
  throw e;
}
__name(__wbg_handle_catch, "__wbg_handle_catch");
function __wbg_call_guard() {
  __wbg_terminated_addr ??= wasm.__instance_terminated.value / 4;
  const flag = getInt32ArrayMemory0()[__wbg_terminated_addr];
  if (flag) {
    if (!__wbg_called_abort) {
      __wbg_call_abort_hook();
    }
    throw new Error("Module terminated");
  }
}
__name(__wbg_call_guard, "__wbg_call_guard");
function __wasm_bindgen_func_elem_413(arg0, arg1) {
  __wbg_call_guard();
  try {
    wasm.__wasm_bindgen_func_elem_413(arg0, arg1);
  } catch (e) {
    __wbg_handle_catch(e);
  }
}
__name(__wasm_bindgen_func_elem_413, "__wasm_bindgen_func_elem_413");
function __wasm_bindgen_func_elem_410(arg0, arg1) {
  let ret;
  __wbg_call_guard();
  try {
    ret = wasm.__wasm_bindgen_func_elem_410(arg0, arg1);
  } catch (e) {
    __wbg_handle_catch(e);
  }
  return ret;
}
__name(__wasm_bindgen_func_elem_410, "__wasm_bindgen_func_elem_410");
function __wasm_bindgen_func_elem_1186(arg0, arg1, arg2, arg3) {
  __wbg_call_guard();
  try {
    wasm.__wasm_bindgen_func_elem_1186(arg0, arg1, arg2, arg3);
  } catch (e) {
    __wbg_handle_catch(e);
  }
}
__name(__wasm_bindgen_func_elem_1186, "__wasm_bindgen_func_elem_1186");
function __wasm_bindgen_func_elem_1151(arg0, arg1, arg2) {
  try {
    const retptr = wasm.__wbindgen_add_to_stack_pointer(-16) >>> 0;
    __wbg_call_guard();
    try {
      wasm.__wasm_bindgen_func_elem_1151(retptr, arg0, arg1, arg2);
    } catch (e) {
      __wbg_handle_catch(e);
    }
    var r0 = getDataViewMemory0().getInt32(retptr + 4 * 0, true);
    var r1 = getDataViewMemory0().getInt32(retptr + 4 * 1, true);
    if (r1) {
      throw takeFromExternrefTable0(r0);
    }
  } finally {
    wasm.__wbindgen_add_to_stack_pointer(16);
  }
}
__name(__wasm_bindgen_func_elem_1151, "__wasm_bindgen_func_elem_1151");
var __wbindgen_enum_ReadableStreamType = ["bytes"];
var ContainerStartupOptionsFinalization = typeof FinalizationRegistry === "undefined" ? { register: /* @__PURE__ */ __name(() => {
}, "register"), unregister: /* @__PURE__ */ __name(() => {
}, "unregister") } : new FinalizationRegistry((ptr) => wasm.__wbg_containerstartupoptions_free(ptr, 1));
var HubFinalization = typeof FinalizationRegistry === "undefined" ? { register: /* @__PURE__ */ __name(() => {
}, "register"), unregister: /* @__PURE__ */ __name(() => {
}, "unregister") } : new FinalizationRegistry((ptr) => wasm.__wbg_hub_free(ptr, 1));
var IntoUnderlyingByteSourceFinalization = typeof FinalizationRegistry === "undefined" ? { register: /* @__PURE__ */ __name(() => {
}, "register"), unregister: /* @__PURE__ */ __name(() => {
}, "unregister") } : new FinalizationRegistry((ptr) => wasm.__wbg_intounderlyingbytesource_free(ptr, 1));
var IntoUnderlyingSinkFinalization = typeof FinalizationRegistry === "undefined" ? { register: /* @__PURE__ */ __name(() => {
}, "register"), unregister: /* @__PURE__ */ __name(() => {
}, "unregister") } : new FinalizationRegistry((ptr) => wasm.__wbg_intounderlyingsink_free(ptr, 1));
var IntoUnderlyingSourceFinalization = typeof FinalizationRegistry === "undefined" ? { register: /* @__PURE__ */ __name(() => {
}, "register"), unregister: /* @__PURE__ */ __name(() => {
}, "unregister") } : new FinalizationRegistry((ptr) => wasm.__wbg_intounderlyingsource_free(ptr, 1));
var MinifyConfigFinalization = typeof FinalizationRegistry === "undefined" ? { register: /* @__PURE__ */ __name(() => {
}, "register"), unregister: /* @__PURE__ */ __name(() => {
}, "unregister") } : new FinalizationRegistry((ptr) => wasm.__wbg_minifyconfig_free(ptr, 1));
var R2RangeFinalization = typeof FinalizationRegistry === "undefined" ? { register: /* @__PURE__ */ __name(() => {
}, "register"), unregister: /* @__PURE__ */ __name(() => {
}, "unregister") } : new FinalizationRegistry((ptr) => wasm.__wbg_r2range_free(ptr, 1));
function addToExternrefTable0(obj) {
  const idx = wasm.__wbindgen_export5();
  wasm.__wbindgen_externrefs.set(idx, obj);
  return idx;
}
__name(addToExternrefTable0, "addToExternrefTable0");
var CLOSURE_DTORS = typeof FinalizationRegistry === "undefined" ? { register: /* @__PURE__ */ __name(() => {
}, "register"), unregister: /* @__PURE__ */ __name(() => {
}, "unregister") } : new FinalizationRegistry((state) => wasm.__wbindgen_export7(state.a, state.b));
function debugString(val) {
  switch (typeof val) {
    // primitive types
    case "number":
    case "boolean":
    case "undefined":
      return `${val}`;
    case "string":
      return JSON.stringify(val);
    case "bigint":
      return `${val}n`;
    case "symbol":
      return val.description !== void 0 ? `Symbol(${val.description})` : "Symbol";
    case "function":
      return typeof val.name === "string" && val.name !== "" ? `Function(${val.name})` : "Function";
    case "object": {
      if (val === null) {
        return "null";
      }
      if (Array.isArray(val)) {
        return "[" + Array.from(val, debugString).join(", ") + "]";
      }
      if (val instanceof Error) {
        return `${val.name}: ${val.message}
${val.stack}`;
      }
      const toStringOutput = toString.call(val);
      const className = /\[object ([^\]]+)\]/.exec(toStringOutput)?.[1];
      if (className === void 0) {
        return toStringOutput;
      }
      if (className === "Object") {
        try {
          return "Object(" + JSON.stringify(val) + ")";
        } catch (_) {
          return "Object";
        }
      }
      return className;
    }
  }
}
__name(debugString, "debugString");
function getArrayJsValueFromWasm0(ptr, len) {
  ptr = ptr >>> 0;
  const mem = getDataViewMemory0();
  const result = [];
  for (let i = ptr; i < ptr + 4 * len; i += 4) {
    result.push(wasm.__wbindgen_externrefs.get(mem.getUint32(i, true)));
  }
  wasm.__wbindgen_export6(ptr, len);
  return result;
}
__name(getArrayJsValueFromWasm0, "getArrayJsValueFromWasm0");
function getArrayU8FromWasm0(ptr, len) {
  ptr = ptr >>> 0;
  return getUint8ArrayMemory0().subarray(ptr / 1, ptr / 1 + len);
}
__name(getArrayU8FromWasm0, "getArrayU8FromWasm0");
var cachedDataViewMemory0 = null;
function getDataViewMemory0() {
  if (cachedDataViewMemory0 === null || cachedDataViewMemory0.buffer.detached === true || cachedDataViewMemory0.buffer.detached === void 0 && cachedDataViewMemory0.buffer !== wasm.memory.buffer) {
    cachedDataViewMemory0 = new DataView(wasm.memory.buffer);
  }
  return cachedDataViewMemory0;
}
__name(getDataViewMemory0, "getDataViewMemory0");
var cachedInt32ArrayMemory0 = null;
function getInt32ArrayMemory0() {
  if (cachedInt32ArrayMemory0 === null || cachedInt32ArrayMemory0.byteLength === 0) {
    cachedInt32ArrayMemory0 = new Int32Array(wasm.memory.buffer);
  }
  return cachedInt32ArrayMemory0;
}
__name(getInt32ArrayMemory0, "getInt32ArrayMemory0");
function getStringFromWasm0(ptr, len) {
  ptr = ptr >>> 0;
  if (len <= 12) {
    const mem = getUint8ArrayMemory0();
    const end = ptr + len;
    let str = "";
    let i = ptr;
    for (; i + 4 <= end; i += 4) {
      const a = mem[i], b = mem[i + 1], c = mem[i + 2], d = mem[i + 3];
      if ((a | b | c | d) > 127) break;
      str += String.fromCharCode(a, b, c, d);
    }
    for (; i < end; i++) {
      if (mem[i] > 127) break;
      str += String.fromCharCode(mem[i]);
    }
    if (i === end) return str;
  }
  return decodeText(getUint8ArrayMemory0().subarray(ptr, ptr + len));
}
__name(getStringFromWasm0, "getStringFromWasm0");
var cachedUint8ArrayMemory0 = null;
function getUint8ArrayMemory0() {
  if (cachedUint8ArrayMemory0 === null || cachedUint8ArrayMemory0.byteLength === 0) {
    cachedUint8ArrayMemory0 = new Uint8Array(wasm.memory.buffer);
  }
  return cachedUint8ArrayMemory0;
}
__name(getUint8ArrayMemory0, "getUint8ArrayMemory0");
function isLikeNone(x) {
  return x === void 0 || x === null;
}
__name(isLikeNone, "isLikeNone");
function makeMutClosure(arg0, arg1, f) {
  const state = { a: arg0, b: arg1, cnt: 1 };
  const real = /* @__PURE__ */ __name((...args) => {
    state.cnt++;
    const a = state.a;
    state.a = 0;
    try {
      return f(a, state.b, ...args);
    } finally {
      state.a = a;
      real._wbg_cb_unref();
    }
  }, "real");
  real._wbg_cb_unref = () => {
    if (--state.cnt === 0) {
      wasm.__wbindgen_export7(state.a, state.b);
      state.a = 0;
      CLOSURE_DTORS.unregister(state);
    }
  };
  CLOSURE_DTORS.register(real, state, state);
  return real;
}
__name(makeMutClosure, "makeMutClosure");
function passArrayJsValueToWasm0(array, malloc) {
  const ptr = malloc(array.length * 4, 4) >>> 0;
  for (let i = 0; i < array.length; i++) {
    const add = addToExternrefTable0(array[i]);
    getDataViewMemory0().setUint32(ptr + 4 * i, add, true);
  }
  WASM_VECTOR_LEN = array.length;
  return ptr;
}
__name(passArrayJsValueToWasm0, "passArrayJsValueToWasm0");
function passStringToWasm0(arg, malloc, realloc) {
  if (realloc === void 0) {
    const buf = cachedTextEncoder.encode(arg);
    const ptr2 = malloc(buf.length, 1) >>> 0;
    getUint8ArrayMemory0().subarray(ptr2, ptr2 + buf.length).set(buf);
    WASM_VECTOR_LEN = buf.length;
    return ptr2;
  }
  let len = arg.length;
  let ptr = malloc(len, 1) >>> 0;
  const mem = getUint8ArrayMemory0();
  let offset = 0;
  for (; offset < len; offset++) {
    const code = arg.charCodeAt(offset);
    if (code > 127) break;
    mem[ptr + offset] = code;
  }
  if (offset !== len) {
    if (offset !== 0) {
      arg = arg.slice(offset);
    }
    ptr = realloc(ptr, len, len = offset + arg.length * 3, 1) >>> 0;
    const view = getUint8ArrayMemory0().subarray(ptr + offset, ptr + len);
    const ret = cachedTextEncoder.encodeInto(arg, view);
    offset += ret.written;
    ptr = realloc(ptr, len, offset, 1) >>> 0;
  }
  WASM_VECTOR_LEN = offset;
  return ptr;
}
__name(passStringToWasm0, "passStringToWasm0");
function takeFromExternrefTable0(idx) {
  const value = wasm.__wbindgen_externrefs.get(idx);
  wasm.__wbindgen_export8(idx);
  return value;
}
__name(takeFromExternrefTable0, "takeFromExternrefTable0");
var cachedTextDecoder = new TextDecoder("utf-8", { ignoreBOM: true });
cachedTextDecoder.decode();
function decodeText(bytes) {
  return cachedTextDecoder.decode(bytes);
}
__name(decodeText, "decodeText");
var cachedTextEncoder = new TextEncoder();
if (!("encodeInto" in cachedTextEncoder)) {
  cachedTextEncoder.encodeInto = function(arg, view) {
    const buf = cachedTextEncoder.encode(arg);
    view.set(buf);
    return {
      read: arg.length,
      written: buf.length
    };
  };
}
var WASM_VECTOR_LEN = 0;
var wasmInstance = new WebAssembly.Instance(wasmModule, __wbg_get_imports());
var wasm = wasmInstance.exports;
wasm.__wbindgen_start();

// crates/worker/build/index.js
var Entrypoint = class extends WorkerEntrypoint {
  static {
    __name(this, "Entrypoint");
  }
};
Entrypoint.prototype.fetch = /* @__PURE__ */ __name(function fetch2(arg) {
  return fetch.call(this, arg, this.env, this.ctx);
}, "fetch");
var build_default = Entrypoint;
var ContainerStartupOptions2 = ContainerStartupOptions;
var Hub2 = Hub;
var MinifyConfig2 = MinifyConfig;
var R2Range2 = R2Range;

// ../../AppData/Local/npm-cache/_npx/c943b712072b77c4/node_modules/wrangler/templates/middleware/middleware-ensure-req-body-drained.ts
var drainBody = /* @__PURE__ */ __name(async (request, env, _ctx, middlewareCtx) => {
  try {
    return await middlewareCtx.next(request, env);
  } finally {
    try {
      if (request.body !== null && !request.bodyUsed) {
        const reader = request.body.getReader();
        while (!(await reader.read()).done) {
        }
      }
    } catch (e) {
      console.error("Failed to drain the unused request body.", e);
    }
  }
}, "drainBody");
var middleware_ensure_req_body_drained_default = drainBody;

// ../../AppData/Local/npm-cache/_npx/c943b712072b77c4/node_modules/wrangler/templates/middleware/middleware-miniflare3-json-error.ts
function reduceError(e) {
  return {
    name: e?.name,
    message: e?.message ?? String(e),
    stack: e?.stack,
    cause: e?.cause === void 0 ? void 0 : reduceError(e.cause)
  };
}
__name(reduceError, "reduceError");
var jsonError = /* @__PURE__ */ __name(async (request, env, _ctx, middlewareCtx) => {
  try {
    return await middlewareCtx.next(request, env);
  } catch (e) {
    const error = reduceError(e);
    const body = JSON.stringify(error);
    const headers = {
      "Content-Type": "application/json",
      "MF-Experimental-Error-Stack": "true"
    };
    const encoded = encodeURIComponent(body);
    if (encoded.length <= 8192) {
      headers["MF-Experimental-Error-Stack-Payload"] = encoded;
    }
    return new Response(body, { status: 500, headers });
  }
}, "jsonError");
var middleware_miniflare3_json_error_default = jsonError;

// .wrangler/tmp/bundle-OZEsZf/middleware-insertion-facade.js
var __INTERNAL_WRANGLER_MIDDLEWARE__ = [
  middleware_ensure_req_body_drained_default,
  middleware_miniflare3_json_error_default
];
var middleware_insertion_facade_default = build_default;

// ../../AppData/Local/npm-cache/_npx/c943b712072b77c4/node_modules/wrangler/templates/middleware/common.ts
var __facade_middleware__ = [];
function __facade_register__(...args) {
  __facade_middleware__.push(...args.flat());
}
__name(__facade_register__, "__facade_register__");
function __facade_invokeChain__(request, env, ctx, dispatch, middlewareChain) {
  const [head, ...tail] = middlewareChain;
  const middlewareCtx = {
    dispatch,
    next(newRequest, newEnv) {
      return __facade_invokeChain__(newRequest, newEnv, ctx, dispatch, tail);
    }
  };
  return head(request, env, ctx, middlewareCtx);
}
__name(__facade_invokeChain__, "__facade_invokeChain__");
function __facade_invoke__(request, env, ctx, dispatch, finalMiddleware) {
  return __facade_invokeChain__(request, env, ctx, dispatch, [
    ...__facade_middleware__,
    finalMiddleware
  ]);
}
__name(__facade_invoke__, "__facade_invoke__");

// .wrangler/tmp/bundle-OZEsZf/middleware-loader.entry.ts
var __Facade_ScheduledController__ = class ___Facade_ScheduledController__ {
  constructor(scheduledTime, cron, noRetry) {
    this.scheduledTime = scheduledTime;
    this.cron = cron;
    this.#noRetry = noRetry;
  }
  scheduledTime;
  cron;
  static {
    __name(this, "__Facade_ScheduledController__");
  }
  #noRetry;
  noRetry() {
    if (!(this instanceof ___Facade_ScheduledController__)) {
      throw new TypeError("Illegal invocation");
    }
    this.#noRetry();
  }
};
function wrapExportedHandler(worker) {
  if (__INTERNAL_WRANGLER_MIDDLEWARE__ === void 0 || __INTERNAL_WRANGLER_MIDDLEWARE__.length === 0) {
    return worker;
  }
  for (const middleware of __INTERNAL_WRANGLER_MIDDLEWARE__) {
    __facade_register__(middleware);
  }
  const fetchDispatcher = /* @__PURE__ */ __name(function(request, env, ctx) {
    if (worker.fetch === void 0) {
      throw new Error("Handler does not export a fetch() function.");
    }
    return worker.fetch(request, env, ctx);
  }, "fetchDispatcher");
  return {
    ...worker,
    fetch(request, env, ctx) {
      const dispatcher = /* @__PURE__ */ __name(function(type, init) {
        if (type === "scheduled" && worker.scheduled !== void 0) {
          const controller = new __Facade_ScheduledController__(
            Date.now(),
            init.cron ?? "",
            () => {
            }
          );
          return worker.scheduled(controller, env, ctx);
        }
      }, "dispatcher");
      return __facade_invoke__(request, env, ctx, dispatcher, fetchDispatcher);
    }
  };
}
__name(wrapExportedHandler, "wrapExportedHandler");
function wrapWorkerEntrypoint(klass) {
  if (__INTERNAL_WRANGLER_MIDDLEWARE__ === void 0 || __INTERNAL_WRANGLER_MIDDLEWARE__.length === 0) {
    return klass;
  }
  for (const middleware of __INTERNAL_WRANGLER_MIDDLEWARE__) {
    __facade_register__(middleware);
  }
  return class extends klass {
    #fetchDispatcher = /* @__PURE__ */ __name((request, env, ctx) => {
      this.env = env;
      this.ctx = ctx;
      if (super.fetch === void 0) {
        throw new Error("Entrypoint class does not define a fetch() function.");
      }
      return super.fetch(request);
    }, "#fetchDispatcher");
    #dispatcher = /* @__PURE__ */ __name((type, init) => {
      if (type === "scheduled" && super.scheduled !== void 0) {
        const controller = new __Facade_ScheduledController__(
          Date.now(),
          init.cron ?? "",
          () => {
          }
        );
        return super.scheduled(controller);
      }
    }, "#dispatcher");
    fetch(request) {
      return __facade_invoke__(
        request,
        this.env,
        this.ctx,
        this.#dispatcher,
        this.#fetchDispatcher
      );
    }
  };
}
__name(wrapWorkerEntrypoint, "wrapWorkerEntrypoint");
var WRAPPED_ENTRY;
if (typeof middleware_insertion_facade_default === "object") {
  WRAPPED_ENTRY = wrapExportedHandler(middleware_insertion_facade_default);
} else if (typeof middleware_insertion_facade_default === "function") {
  WRAPPED_ENTRY = wrapWorkerEntrypoint(middleware_insertion_facade_default);
}
var middleware_loader_entry_default = WRAPPED_ENTRY;
export {
  ContainerStartupOptions2 as ContainerStartupOptions,
  Hub2 as Hub,
  MinifyConfig2 as MinifyConfig,
  R2Range2 as R2Range,
  __INTERNAL_WRANGLER_MIDDLEWARE__,
  middleware_loader_entry_default as default
};
//# sourceMappingURL=index.js.map
