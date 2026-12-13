// error: unterminated
// An unterminated string literal in a macro argument that is dropped
// unused must still be diagnosed (N3220 5.3/6.4.5: the source must
// decompose into preprocessing tokens; gcc says
// 'missing terminating " character' and refuses this program).
// chellsey silently accepts it: DROP's argument is never promoted, so
// the unterminated literal vanishes and the program compiles.
#define DROP(x) 42
int main(void) { return DROP("abc); }
