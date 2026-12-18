#ifndef RISP_RT_H
#define RISP_RT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct RispString RispString;

/** Create a new owned string (+1) from a NUL-terminated C string. */
RispString *risp_str_from_cstr(const char *s);

/** Increment refcount; returns `s`. */
RispString *risp_str_retain(RispString *s);

/** Decrement refcount; frees when it reaches 0. */
void risp_str_release(RispString *s);

/** Concatenate; does not consume `a`/`b`. Returns new owned string (+1). */
RispString *risp_str_concat(RispString *a, RispString *b);

/** Byte length (not including NUL). */
int risp_str_len(RispString *s);

/** Value equality (byte-wise). NULL is treated as an empty string. */
int risp_str_eq(RispString *a, RispString *b);

/** Borrowed NUL-terminated pointer for printf/puts. */
const char *risp_str_cstr(RispString *s);

/** Format integers/floats as a newly allocated owned string (+1). */
RispString *risp_i32_to_str(int32_t v);
RispString *risp_i64_to_str(int64_t v);
RispString *risp_f32_to_str(float v);
RispString *risp_f64_to_str(double v);

/** Report an out-of-bounds array access to stderr and abort. */
void risp_array_bounds_fail(int idx, int len);

/**
 * Report an arithmetic fault to stderr and abort.
 * kind 0 = division by zero, kind 1 = integer overflow.
 */
void risp_arith_fail(int kind);

/* Saturating float-to-int conversions (Rust-like): NaN -> 0, out-of-range
 * clamps to the integer bounds, otherwise truncates toward zero. */
int32_t risp_f64_to_i32(double x);
int64_t risp_f64_to_i64(double x);
int32_t risp_f32_to_i32(float x);
int64_t risp_f32_to_i64(float x);

/** Allocate `size` bytes for a `Box` (aborts on OOM). */
void *risp_box_alloc(size_t size);

/** Free a box pointer; no-op when `p` is NULL. */
void risp_box_free(void *p);

/* ---- Generic Vec (unique owned, type-erased elements) ----
 *
 * The codegen passes the LLVM size of the element type to `risp_vec_new` and
 * stores/loads elements through the pointers returned by push/get. Element
 * drops (e.g. refcounted `str` elements) are emitted by codegen before
 * `risp_vec_free_raw`, which only releases the vector buffer and header.
 */

typedef struct RispVec RispVec;

/** Allocate an empty vector with `elem_size` bytes per element (aborts on bad size/OOM). */
RispVec *risp_vec_new(size_t elem_size);

/** Ensure capacity, append an uninitialized slot, and return a pointer to it. */
void *risp_vec_push_slot(RispVec *v);

/** Return a pointer to element `idx`; aborts on NULL vector or out-of-bounds index. */
void *risp_vec_get_ptr(RispVec *v, int idx);

/**
 * Shrink the vector by one and return a pointer to the last element slot.
 * Aborts on NULL vector or empty vector (caller transfers ownership out).
 */
void *risp_vec_pop_ptr(RispVec *v);

/** Number of elements (0 for NULL). */
int risp_vec_len(RispVec *v);

/** Free the vector buffer and header only; does not drop elements. */
void risp_vec_free_raw(RispVec *v);

/* ---- Generic Rc / Weak ----
 *
 * Layout: [RispRcHeader][payload...]
 * Language pointers always refer to the payload.
 * Weak and Rc share the same payload address; counts live in the header.
 * When strong hits 0, codegen drops the payload then calls
 * `risp_rc_after_payload_drop`. Weak release may free the block.
 */

/** Allocate header+payload; strong=1, weak=1. Returns payload pointer. */
void *risp_rc_alloc(size_t payload_size);

/** Increment strong; returns payload. */
void *risp_rc_retain(void *payload);

/**
 * Decrement strong; returns new strong count.
 * When the result is 0, caller must drop payload then call
 * `risp_rc_after_payload_drop`.
 */
int risp_rc_release_strong(void *payload);

/** After payload drop when strong==0: decrement weak; free if weak==0. */
void risp_rc_after_payload_drop(void *payload);

/** Create a Weak from Rc (increments weak). Same payload pointer. */
void *risp_weak_from(void *payload);

/**
 * Upgrade Weak → Rc. Returns payload with strong++ if alive, else NULL.
 */
void *risp_weak_upgrade(void *payload);

/** Decrement weak; free block if strong==0 and weak==0. */
void risp_weak_release(void *payload);

/** Report `rc-deref` on a null Rc (e.g. a failed `upgrade`) to stderr and abort. */
void risp_rc_null_fail(void);

#ifdef __cplusplus
}
#endif

#endif /* RISP_RT_H */
