// Conditional feature-test operator is rejected as TBD.
// It must be evaluated in #if (N3220 6.10.2).
#if __has_embed("pp_has_embed.c")
int main(){return 0;}
#else
int main(){return 1;}
#endif
