/* GNU `weak`: weak definitions bind STB_WEAK (a strong definition in
   another translation unit overrides them — see tests/driver.rs), and an
   undefined weak reference resolves to a null address instead of failing
   the link. */
__attribute__((weak)) int wf(void) { return 3; }
__attribute__((weak)) int wo = 4;
__attribute__((weak)) int wt;
__attribute__((weak)) int plain_declared(void);
int plain_declared(void) { return 5; }
__attribute__((weak)) extern int missing_obj;
__attribute__((weak)) int missing_fn(void);

int main(void)
{
    int fails = 0;
    if (wf() != 3) fails += 1;
    if (wo != 4) fails += 1;
    if (wt != 0) fails += 1;
    /* Weakness sticks from the declaration to a plain definition. */
    if (plain_declared() != 5) fails += 1;
    if (&missing_obj != 0) fails += 1;
    if (&missing_fn != 0) fails += 1;
    return fails;
}
