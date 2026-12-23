__thread int local_exec __attribute__((tls_model("local-exec"))) = 1;
__thread int initial_exec __attribute__((tls_model("initial-exec"))) = 2;
__thread int local_dynamic __attribute__((tls_model("local-dynamic"))) = 3;
__thread int global_dynamic __attribute__((tls_model("global-dynamic"))) = 4;

int main(void) {
    return local_exec + initial_exec + local_dynamic + global_dynamic - 10;
}
