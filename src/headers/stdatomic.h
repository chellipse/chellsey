/* <stdatomic.h>: ISO C11/C17/C23 atomic types and operations (7.17). */
#ifndef _CHELLSEY_STDATOMIC_H
#define _CHELLSEY_STDATOMIC_H

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L
#define __STDC_VERSION_STDATOMIC_H__ 202311L
#endif

#define ATOMIC_BOOL_LOCK_FREE     __GCC_ATOMIC_BOOL_LOCK_FREE
#define ATOMIC_CHAR_LOCK_FREE     __GCC_ATOMIC_CHAR_LOCK_FREE
#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L
#define ATOMIC_CHAR8_T_LOCK_FREE  __GCC_ATOMIC_CHAR8_T_LOCK_FREE
#endif
#define ATOMIC_CHAR16_T_LOCK_FREE __GCC_ATOMIC_CHAR16_T_LOCK_FREE
#define ATOMIC_CHAR32_T_LOCK_FREE __GCC_ATOMIC_CHAR32_T_LOCK_FREE
#define ATOMIC_WCHAR_T_LOCK_FREE  __GCC_ATOMIC_WCHAR_T_LOCK_FREE
#define ATOMIC_SHORT_LOCK_FREE    __GCC_ATOMIC_SHORT_LOCK_FREE
#define ATOMIC_INT_LOCK_FREE      __GCC_ATOMIC_INT_LOCK_FREE
#define ATOMIC_LONG_LOCK_FREE     __GCC_ATOMIC_LONG_LOCK_FREE
#define ATOMIC_LLONG_LOCK_FREE    __GCC_ATOMIC_LLONG_LOCK_FREE
#define ATOMIC_POINTER_LOCK_FREE  __GCC_ATOMIC_POINTER_LOCK_FREE

#if !(defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L)
#define ATOMIC_VAR_INIT(value) (value)
#endif
#define atomic_init(obj, val)  __atomic_store_n((obj), (val), __ATOMIC_RELAXED)

typedef enum memory_order {
    memory_order_relaxed = __ATOMIC_RELAXED,
    memory_order_consume = __ATOMIC_CONSUME,
    memory_order_acquire = __ATOMIC_ACQUIRE,
    memory_order_release = __ATOMIC_RELEASE,
    memory_order_acq_rel = __ATOMIC_ACQ_REL,
    memory_order_seq_cst = __ATOMIC_SEQ_CST
} memory_order;

#define kill_dependency(y) (y)

static inline void atomic_thread_fence(memory_order __order) {
    __atomic_thread_fence(__order);
}

static inline void atomic_signal_fence(memory_order __order) {
    __atomic_signal_fence(__order);
}

#define atomic_thread_fence(order) __atomic_thread_fence(order)
#define atomic_signal_fence(order) __atomic_signal_fence(order)

#define atomic_is_lock_free(obj) __atomic_is_lock_free(sizeof(*(obj)), (obj))

typedef _Atomic _Bool               atomic_bool;
typedef _Atomic char                atomic_char;
typedef _Atomic signed char         atomic_schar;
typedef _Atomic unsigned char       atomic_uchar;
typedef _Atomic short               atomic_short;
typedef _Atomic unsigned short      atomic_ushort;
typedef _Atomic int                 atomic_int;
typedef _Atomic unsigned int        atomic_uint;
typedef _Atomic long                atomic_long;
typedef _Atomic unsigned long       atomic_ulong;
typedef _Atomic long long           atomic_llong;
typedef _Atomic unsigned long long  atomic_ullong;
#ifdef __CHAR8_TYPE__
typedef _Atomic __CHAR8_TYPE__      atomic_char8_t;
#endif
typedef _Atomic __CHAR16_TYPE__     atomic_char16_t;
typedef _Atomic __CHAR32_TYPE__     atomic_char32_t;
typedef _Atomic __WCHAR_TYPE__      atomic_wchar_t;
typedef _Atomic __INT_LEAST8_TYPE__   atomic_int_least8_t;
typedef _Atomic __UINT_LEAST8_TYPE__  atomic_uint_least8_t;
typedef _Atomic __INT_LEAST16_TYPE__  atomic_int_least16_t;
typedef _Atomic __UINT_LEAST16_TYPE__ atomic_uint_least16_t;
typedef _Atomic __INT_LEAST32_TYPE__  atomic_int_least32_t;
typedef _Atomic __UINT_LEAST32_TYPE__ atomic_uint_least32_t;
typedef _Atomic __INT_LEAST64_TYPE__  atomic_int_least64_t;
typedef _Atomic __UINT_LEAST64_TYPE__ atomic_uint_least64_t;
typedef _Atomic __INT_FAST8_TYPE__    atomic_int_fast8_t;
typedef _Atomic __UINT_FAST8_TYPE__   atomic_uint_fast8_t;
typedef _Atomic __INT_FAST16_TYPE__   atomic_int_fast16_t;
typedef _Atomic __UINT_FAST16_TYPE__  atomic_uint_fast16_t;
typedef _Atomic __INT_FAST32_TYPE__   atomic_int_fast32_t;
typedef _Atomic __UINT_FAST32_TYPE__  atomic_uint_fast32_t;
typedef _Atomic __INT_FAST64_TYPE__   atomic_int_fast64_t;
typedef _Atomic __UINT_FAST64_TYPE__  atomic_uint_fast64_t;
typedef _Atomic __INTPTR_TYPE__       atomic_intptr_t;
typedef _Atomic __UINTPTR_TYPE__      atomic_uintptr_t;
typedef _Atomic __SIZE_TYPE__         atomic_size_t;
typedef _Atomic __PTRDIFF_TYPE__      atomic_ptrdiff_t;
typedef _Atomic __INTMAX_TYPE__       atomic_intmax_t;
typedef _Atomic __UINTMAX_TYPE__      atomic_uintmax_t;

#define atomic_store_explicit(obj, val, order) \
    __atomic_store_n((obj), (val), (order))
#define atomic_store(obj, val) \
    atomic_store_explicit((obj), (val), memory_order_seq_cst)

#define atomic_load_explicit(obj, order) \
    __atomic_load_n((obj), (order))
#define atomic_load(obj) \
    atomic_load_explicit((obj), memory_order_seq_cst)

#define atomic_exchange_explicit(obj, val, order) \
    __atomic_exchange_n((obj), (val), (order))
#define atomic_exchange(obj, val) \
    atomic_exchange_explicit((obj), (val), memory_order_seq_cst)

#define atomic_compare_exchange_strong_explicit(obj, exp, des, suc, fail) \
    __atomic_compare_exchange_n((obj), (exp), (des), 0, (suc), (fail))
#define atomic_compare_exchange_strong(obj, exp, des) \
    atomic_compare_exchange_strong_explicit( \
        (obj), (exp), (des), memory_order_seq_cst, memory_order_seq_cst)

#define atomic_compare_exchange_weak_explicit(obj, exp, des, suc, fail) \
    __atomic_compare_exchange_n((obj), (exp), (des), 1, (suc), (fail))
#define atomic_compare_exchange_weak(obj, exp, des) \
    atomic_compare_exchange_weak_explicit( \
        (obj), (exp), (des), memory_order_seq_cst, memory_order_seq_cst)

#define atomic_fetch_add_explicit(obj, val, order) \
    __c11_atomic_fetch_add((obj), (val), (order))
#define atomic_fetch_add(obj, val) \
    atomic_fetch_add_explicit((obj), (val), memory_order_seq_cst)

#define atomic_fetch_sub_explicit(obj, val, order) \
    __c11_atomic_fetch_sub((obj), (val), (order))
#define atomic_fetch_sub(obj, val) \
    atomic_fetch_sub_explicit((obj), (val), memory_order_seq_cst)

#define atomic_fetch_or_explicit(obj, val, order) \
    __atomic_fetch_or((obj), (val), (order))
#define atomic_fetch_or(obj, val) \
    atomic_fetch_or_explicit((obj), (val), memory_order_seq_cst)

#define atomic_fetch_xor_explicit(obj, val, order) \
    __atomic_fetch_xor((obj), (val), (order))
#define atomic_fetch_xor(obj, val) \
    atomic_fetch_xor_explicit((obj), (val), memory_order_seq_cst)

#define atomic_fetch_and_explicit(obj, val, order) \
    __atomic_fetch_and((obj), (val), (order))
#define atomic_fetch_and(obj, val) \
    atomic_fetch_and_explicit((obj), (val), memory_order_seq_cst)

typedef struct {
    _Atomic _Bool __val;
} atomic_flag;

#define ATOMIC_FLAG_INIT { 0 }

static inline _Bool atomic_flag_test_and_set_explicit(
    volatile atomic_flag *__obj, memory_order __order) {
    return __atomic_test_and_set(&__obj->__val, __order);
}

static inline _Bool atomic_flag_test_and_set(volatile atomic_flag *__obj) {
    return __atomic_test_and_set(&__obj->__val, __ATOMIC_SEQ_CST);
}

static inline void atomic_flag_clear_explicit(
    volatile atomic_flag *__obj, memory_order __order) {
    __atomic_clear(&__obj->__val, __order);
}

static inline void atomic_flag_clear(volatile atomic_flag *__obj) {
    __atomic_clear(&__obj->__val, __ATOMIC_SEQ_CST);
}

#define atomic_flag_test_and_set_explicit(obj, order) \
    __atomic_test_and_set(&(obj)->__val, (order))
#define atomic_flag_test_and_set(obj) \
    __atomic_test_and_set(&(obj)->__val, __ATOMIC_SEQ_CST)
#define atomic_flag_clear_explicit(obj, order) \
    __atomic_clear(&(obj)->__val, (order))
#define atomic_flag_clear(obj) \
    __atomic_clear(&(obj)->__val, __ATOMIC_SEQ_CST)

#endif
