// error: unterminated
// An unterminated string literal in a macro argument that is dropped
// unused must still be diagnosed (N3220 5.3/6.4.5: the source must
// decompose into preprocessing tokens; gcc says
// 'missing terminating " character' and refuses this program).
#define DROP(x) 42
int main(void) { return DROP("abc); }
// ---
// error: unterminated
// Same for an unterminated character constant in a dropped argument.
#define DROP(x) 42
int main(void) { return DROP('a); }
// ---
// error: unterminated
int main(void) { const char *s = "abc; return 0; }
// ---
// error: unterminated
int main(void) { return 'a; }
// ---
// error: unterminated
// Unterminated literals are diagnosed even in skipped groups.
#if 0
"abc
#endif
int main(void) { return 0; }
// ---
// error: unterminated
#define DROP(x) 42
int main(void) { return DROP(u8"abc); }
// ---
// error: unterminated
// The closing quote is escaped, so the literal never terminates.
#define DROP(x) 42
int main(void) { return DROP("abc\"); }
