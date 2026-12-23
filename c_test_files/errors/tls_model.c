// error: `tls_model` argument must be one of
__thread int object __attribute__((tls_model("invalid")));
// ---
// error: `tls_model` argument not a string
__thread int object __attribute__((tls_model(1)));
