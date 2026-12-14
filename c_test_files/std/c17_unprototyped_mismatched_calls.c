// std: c17
/* Calls made while only a `()` declaration is visible are checked and
   promoted at that call site, with no parameter count or type to check
   against. A prototyped declaration or definition of the same function
   appearing later does not retroactively govern those calls, and does
   not make them a compile-time error: the arguments travel as the
   promoted values the call site produced. Passing the wrong number of
   arguments, or one of the wrong type, is undefined behaviour if the
   callee actually reads the mismatched parameter, so the callees here
   are written to ignore the parameters their early callers get wrong;
   what is pinned down is that control reaches them, with the arguments
   the early call site sent, rather than the compiler rejecting a call
   it can no longer describe. */

int no_args();
int one_signed();
double sink_double();
int takes_one();

/* Written before any prototype of the callee is visible: none of these
   calls is written against the definition that follows it. */
int call_with_none(void) { return no_args(); }
int call_with_int_for_double(void) {
    sink_double(7);
    return 5;
}
int call_with_extras(void) { return takes_one(9, 12345, 2.5); }
int call_with_signed(void) { return one_signed(17); }

int no_args(int ignored) { (void)ignored; return 41; }
int one_signed(int value) { return value + 1; }
double sink_double(double ignored) { (void)ignored; return 0.5; }
int takes_one(int value) { return value * 3; }

int main(void) {
    if (call_with_none() != 41) return 1;
    if (call_with_int_for_double() != 5) return 2;
    if (call_with_extras() != 27) return 3;
    if (call_with_signed() != 18) return 4;
    /* The other direction around: through the later prototype the same
       functions are called normally. */
    if (no_args(0) != 41) return 5;
    if (takes_one(-2) != -6) return 6;
    return 0;
}
