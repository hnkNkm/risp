#include "risp_rt.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct RispString {
    int refcnt;
    int len;
    char data[];
};

RispString *risp_str_from_cstr(const char *s) {
    if (!s) {
        s = "";
    }
    size_t n = strlen(s);
    RispString *out = (RispString *)malloc(sizeof(RispString) + n + 1);
    if (!out) {
        abort();
    }
    out->refcnt = 1;
    out->len = (int)n;
    memcpy(out->data, s, n + 1);
    return out;
}

RispString *risp_str_retain(RispString *s) {
    if (s) {
        s->refcnt++;
    }
    return s;
}

void risp_str_release(RispString *s) {
    if (!s) {
        return;
    }
    s->refcnt--;
    if (s->refcnt <= 0) {
        free(s);
    }
}

RispString *risp_str_concat(RispString *a, RispString *b) {
    int al = a ? a->len : 0;
    int bl = b ? b->len : 0;
    size_t n = (size_t)al + (size_t)bl;
    RispString *out = (RispString *)malloc(sizeof(RispString) + n + 1);
    if (!out) {
        abort();
    }
    out->refcnt = 1;
    out->len = (int)n;
    if (a && al) {
        memcpy(out->data, a->data, (size_t)al);
    }
    if (b && bl) {
        memcpy(out->data + al, b->data, (size_t)bl);
    }
    out->data[n] = '\0';
    return out;
}

int risp_str_len(RispString *s) {
    return s ? s->len : 0;
}

int risp_str_eq(RispString *a, RispString *b) {
    int al = a ? a->len : 0;
    int bl = b ? b->len : 0;
    if (al != bl) {
        return 0;
    }
    if (al == 0) {
        return 1;
    }
    return memcmp(a->data, b->data, (size_t)al) == 0;
}

const char *risp_str_cstr(RispString *s) {
    return s ? s->data : "";
}

void risp_array_bounds_fail(int idx, int len) {
    fprintf(
        stderr,
        "risp runtime error: array index %d out of bounds for array of length %d\n",
        idx,
        len
    );
    fflush(stderr);
    abort();
}

void risp_arith_fail(int kind) {
    switch (kind) {
    case 0:
        fprintf(stderr, "risp runtime error: division by zero\n");
        break;
    case 1:
        fprintf(stderr, "risp runtime error: integer overflow\n");
        break;
    default:
        fprintf(stderr, "risp runtime error: arithmetic error\n");
        break;
    }
    fflush(stderr);
    abort();
}

int32_t risp_f64_to_i32(double x) {
    if (x != x) {
        return 0;
    }
    if (x >= 2147483648.0) {
        return INT32_MAX;
    }
    if (x <= -2147483648.0) {
        return INT32_MIN;
    }
    return (int32_t)x;
}

int64_t risp_f64_to_i64(double x) {
    if (x != x) {
        return 0;
    }
    // (double)INT64_MAX rounds up to 2^63, so compare against exact +/-2^63
    // bounds instead of INT64_MIN/INT64_MAX thresholds.
    if (x >= 9223372036854775808.0) {
        return INT64_MAX;
    }
    if (x <= -9223372036854775808.0) {
        return INT64_MIN;
    }
    return (int64_t)x;
}

int32_t risp_f32_to_i32(float x) {
    return risp_f64_to_i32((double)x);
}

int64_t risp_f32_to_i64(float x) {
    return risp_f64_to_i64((double)x);
}

void *risp_box_alloc(size_t size) {
    void *p = malloc(size ? size : 1);
    if (!p) {
        abort();
    }
    return p;
}

void risp_box_free(void *p) {
    free(p);
}

/* ---- Vec i32 ---- */

struct RispVecI32 {
    int len;
    int cap;
    int *data;
};

RispVecI32 *risp_vec_i32_new(void) {
    RispVecI32 *v = (RispVecI32 *)malloc(sizeof(RispVecI32));
    if (!v) {
        abort();
    }
    v->len = 0;
    v->cap = 0;
    v->data = NULL;
    return v;
}

void risp_vec_i32_push(RispVecI32 *v, int x) {
    if (!v) {
        abort();
    }
    if (v->len >= v->cap) {
        int ncap = v->cap == 0 ? 4 : v->cap * 2;
        int *nd = (int *)realloc(v->data, (size_t)ncap * sizeof(int));
        if (!nd) {
            abort();
        }
        v->data = nd;
        v->cap = ncap;
    }
    v->data[v->len++] = x;
}

int risp_vec_i32_get(RispVecI32 *v, int idx) {
    if (!v || idx < 0 || idx >= v->len) {
        abort();
    }
    return v->data[idx];
}

int risp_vec_i32_len(RispVecI32 *v) {
    return v ? v->len : 0;
}

void risp_vec_i32_free(RispVecI32 *v) {
    if (!v) {
        return;
    }
    free(v->data);
    free(v);
}

/* ---- Rc / Weak ---- */

typedef struct {
    int strong;
    int weak;
} RispRcHeader;

static RispRcHeader *rc_hdr(void *payload) {
    return ((RispRcHeader *)payload) - 1;
}

void *risp_rc_alloc(size_t payload_size) {
    size_t n = sizeof(RispRcHeader) + (payload_size ? payload_size : 1);
    RispRcHeader *h = (RispRcHeader *)malloc(n);
    if (!h) {
        abort();
    }
    h->strong = 1;
    h->weak = 1; /* allocation holds an implicit weak */
    return (void *)(h + 1);
}

void *risp_rc_retain(void *payload) {
    if (payload) {
        rc_hdr(payload)->strong++;
    }
    return payload;
}

int risp_rc_release_strong(void *payload) {
    if (!payload) {
        return 0;
    }
    RispRcHeader *h = rc_hdr(payload);
    h->strong--;
    return h->strong;
}

void risp_rc_after_payload_drop(void *payload) {
    if (!payload) {
        return;
    }
    RispRcHeader *h = rc_hdr(payload);
    h->weak--;
    if (h->weak <= 0) {
        free(h);
    }
}

void *risp_weak_from(void *payload) {
    if (payload) {
        rc_hdr(payload)->weak++;
    }
    return payload;
}

void *risp_weak_upgrade(void *payload) {
    if (!payload) {
        return NULL;
    }
    RispRcHeader *h = rc_hdr(payload);
    if (h->strong <= 0) {
        return NULL;
    }
    h->strong++;
    return payload;
}

void risp_weak_release(void *payload) {
    if (!payload) {
        return;
    }
    RispRcHeader *h = rc_hdr(payload);
    h->weak--;
    if (h->strong <= 0 && h->weak <= 0) {
        free(h);
    }
}
