/* `#pragma pack`: `pack(n)` caps every member's alignment at n bytes, so
   the record's too; `pack()` and `pack(0)` restore natural alignment;
   `push`/`pop`, with or without an identifier, save and restore the
   value in force. The value in force at a record's closing brace governs
   all its members, whatever changes between them, and it is no scope:
   one set inside a function, or a header, stays in force after it.
   `_Pragma` spellings, from macro expansions too, work alike. Values the
   pragma rejects (not 0 or a power of two to 16) change nothing. */
int printf(const char *, ...);

#define SIZE(T) printf("%-18s size %zu align %zu\n", #T, sizeof(T), _Alignof(T))
#define OFF(T, m) printf("  %s.%s at %zu\n", #T, #m, __builtin_offsetof(T, m))

struct inner { char c; int i; };

#pragma pack(1)
struct p1 { char c; int i; long l; long double ld; short s; };
struct p1_nested { char c; struct inner in; double d; };
union p1_union { char c[3]; int i; };
#pragma pack(2)
struct p2 { char c; int i; long l; long double ld; char e; };
struct p2_array { char c; long a[2]; };
#pragma pack(4)
struct p4 { char c; long l; long double ld; short s; };
struct p4_double { char c; double d; };
#pragma pack(8)
struct p8 { char c; long l; long double ld; };
#pragma pack(16)
struct p16 { char c; long double ld; };
#pragma pack()
struct natural { char c; long double ld; };

#pragma pack(2)
#pragma pack(3)
struct still2 { char c; long l; };
#pragma pack(0)
struct reset0 { char c; long l; };

#pragma pack(push, 2)
struct pushed2 { char c; long l; };
#pragma pack(push, 1)
struct pushed1 { char c; long l; };
#pragma pack(pop)
struct popped2 { char c; long l; };
#pragma pack(pop)
struct popped_natural { char c; long l; };

#pragma pack(push)
#pragma pack(1)
struct after_bare_push { char c; long l; };
#pragma pack(pop)
struct after_bare_pop { char c; long l; };

#pragma pack(push, outer, 1)
#pragma pack(push, 4)
struct inside_named { char c; long l; };
#pragma pack(pop, outer)
struct after_named_pop { char c; long l; };

#pragma pack(2)
#pragma pack(push, 4)
#pragma pack(1)
#pragma pack(push, 8)
#pragma pack(pop)
struct restores_value_at_push { char c; long l; };
#pragma pack(pop)
struct restores_first { char c; long l; };
#pragma pack()

/* the state at the closing brace decides */
struct set_and_reset_inside { char c;
#pragma pack(1)
    long l;
    char d;
#pragma pack()
};
struct outer { char c;
#pragma pack(1)
    struct nested_inside { char c; long l; } in;
    long m;
#pragma pack()
};

_Pragma("pack(1)") struct operator1 { char c; long l; };
#define PUSH2 _Pragma("pack(push, 2)")
#define POP _Pragma("pack(pop)")
PUSH2 struct from_macro { char c; long l; }; POP
struct after_macro_pop { char c; long l; };
#pragma pack()

static unsigned long in_function(void) {
#pragma pack(1)
    struct local { char c; long l; };
    return sizeof(struct local);
}
struct after_function { char c; long l; };
#pragma pack()

#include "pragma_pack_state.h"
struct after_header { char c; long l; };
#pragma pack(pop)
struct header_popped { char c; long l; };

int main(void) {
    SIZE(struct p1); OFF(struct p1, i); OFF(struct p1, l); OFF(struct p1, ld); OFF(struct p1, s);
    SIZE(struct inner);
    SIZE(struct p1_nested); OFF(struct p1_nested, in); OFF(struct p1_nested, d);
    SIZE(union p1_union);
    SIZE(struct p2); OFF(struct p2, i); OFF(struct p2, l); OFF(struct p2, ld); OFF(struct p2, e);
    SIZE(struct p2_array); OFF(struct p2_array, a);
    SIZE(struct p4); OFF(struct p4, l); OFF(struct p4, ld); OFF(struct p4, s);
    SIZE(struct p4_double); OFF(struct p4_double, d);
    SIZE(struct p8); OFF(struct p8, l); OFF(struct p8, ld);
    SIZE(struct p16); OFF(struct p16, ld);
    SIZE(struct natural);
    SIZE(struct still2);
    SIZE(struct reset0);
    SIZE(struct pushed2);
    SIZE(struct pushed1);
    SIZE(struct popped2);
    SIZE(struct popped_natural);
    SIZE(struct after_bare_push);
    SIZE(struct after_bare_pop);
    SIZE(struct inside_named);
    SIZE(struct after_named_pop);
    SIZE(struct restores_value_at_push);
    SIZE(struct restores_first);
    SIZE(struct set_and_reset_inside); OFF(struct set_and_reset_inside, l);
    SIZE(struct nested_inside);
    SIZE(struct outer); OFF(struct outer, in); OFF(struct outer, m);
    SIZE(struct operator1);
    SIZE(struct from_macro);
    SIZE(struct after_macro_pop);
    printf("local %lu\n", in_function());
    SIZE(struct after_function);
    SIZE(struct from_header);
    SIZE(struct after_header);
    SIZE(struct header_popped);
    return 0;
}
