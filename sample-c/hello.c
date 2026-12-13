#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef HAVE_CONFIG_H
#include <config.h>
#endif

#include <hams.h>

static bool c_log_enabled(struct ExternCMetadata logdata) {
    (void)logdata;
    return true;
}

static void c_log_log(const struct ExternCRecord *logdata) {
    if (logdata == NULL) {
        return;
    }

    const char *mod_ptr = logdata->module_path.ptr != NULL
                              ? (const char *)logdata->module_path.ptr
                              : "<unknown>";
    int mod_len = logdata->module_path.ptr != NULL
                      ? (int)logdata->module_path.len
                      : 9;

    const char *msg_ptr = logdata->message.ptr != NULL
                              ? (const char *)logdata->message.ptr
                              : "";
    int msg_len = logdata->message.ptr != NULL
                      ? (int)logdata->message.len
                      : 0;

    printf("C Log(%.*s): %.*s\n", mod_len, mod_ptr, msg_len, msg_ptr);
}

static void c_log_flush(void) {
    fflush(stdout);
}

static void print_last_error(const char *context) {
    int err_len = hams_last_error_length();
    if (err_len <= 0) {
        fprintf(stderr, "%s: no last error recorded\n", context);
        return;
    }

    char *buf = (char *)malloc((size_t)err_len);
    if (buf == NULL) {
        fprintf(stderr, "%s: failed to allocate %d bytes for error message\n", context, err_len);
        hams_clear_last_error();
        return;
    }

    int written = hams_last_error_message(buf, err_len);
    if (written > 0) {
        fprintf(stderr, "%s: %s\n", context, buf);
    } else {
        fprintf(stderr, "%s: failed to read last error message (%d)\n", context, written);
    }

    free(buf);
    hams_clear_last_error();
}

static char *c_prometheus_cb(const void *state) {
    (void)state;
    static const char metrics[] = "# TYPE sample_c_up gauge\nsample_c_up 1\n";
    char *copy = (char *)malloc(sizeof(metrics));
    if (copy != NULL) {
        memcpy(copy, metrics, sizeof(metrics));
    }
    return copy;
}

static void c_prometheus_free(char *ptr) {
    free(ptr);
}

int main(void) {
    printf("sizeof(ExternCRecord) = %zu\n", sizeof(ExternCRecord));
    printf("sizeof(ExternCRecord*) = %zu\n", sizeof(ExternCRecord *));
    printf("sizeof(RustStr) = %zu\n", sizeof(RustStr));
    printf("sizeof(RustString) = %zu\n", sizeof(RustString));
    printf("sizeof(ExternCMetadata) = %zu\n", sizeof(ExternCMetadata));

    struct LogParam c_log = {
        c_log_enabled,
        c_log_log,
        c_log_flush,
        ExternCLevelFilter_Info,
    };

    if (hams_logger_init(c_log) != 1) {
        print_last_error("hams_logger_init failed");
        return 1;
    }

    char *lib_version = hams_version();
    if (lib_version == NULL) {
        print_last_error("hams_version failed");
        return 1;
    }
    printf("libhams version: %s\n", lib_version);
    hams_version_free(lib_version);

    struct Hams *hams = hams_new("sample-c", "0.1.0", "127.0.0.1:18088", true);
    if (hams == NULL) {
        print_last_error("hams_new failed");
        return 2;
    }

    int rc = 0;
    struct Manual *manual = NULL;
    struct Kick *kick = NULL;
    bool started = false;
    bool prometheus_registered = false;

    if (hams_register_prometheus(hams, c_prometheus_cb, c_prometheus_free, NULL) != 1) {
        print_last_error("hams_register_prometheus failed");
        rc = 3;
        goto cleanup;
    }
    prometheus_registered = true;

    manual = probe_manual_new("c_manual", false);
    if (manual == NULL) {
        print_last_error("probe_manual_new failed");
        rc = 4;
        goto cleanup;
    }

    if (probe_manual_enable(manual) != 1) {
        print_last_error("probe_manual_enable failed");
        rc = 4;
        goto cleanup;
    }

    BoxedHealthProbe *alive_manual = probe_manual_boxed(manual);
    if (alive_manual == NULL) {
        print_last_error("probe_manual_boxed(alive) failed");
        rc = 5;
        goto cleanup;
    }
    if (hams_alive_insert(hams, alive_manual) != 1) {
        print_last_error("hams_alive_insert(manual) failed");
        rc = 5;
        goto cleanup;
    }

    BoxedHealthProbe *ready_manual = probe_manual_boxed(manual);
    if (ready_manual == NULL) {
        print_last_error("probe_manual_boxed(ready) failed");
        rc = 5;
        goto cleanup;
    }
    if (hams_ready_insert(hams, ready_manual) != 1) {
        print_last_error("hams_ready_insert(manual) failed");
        rc = 5;
        goto cleanup;
    }

    BoxedHealthProbe *startup_manual = probe_manual_boxed(manual);
    if (startup_manual == NULL) {
        print_last_error("probe_manual_boxed(startup) failed");
        rc = 5;
        goto cleanup;
    }
    if (hams_startup_insert(hams, startup_manual) != 1) {
        print_last_error("hams_startup_insert(manual) failed");
        rc = 5;
        goto cleanup;
    }

    kick = probe_kick_new("c_kick", 5000);
    if (kick == NULL) {
        print_last_error("probe_kick_new failed");
        rc = 6;
        goto cleanup;
    }

    BoxedHealthProbe *alive_kick = probe_kick_boxed(kick);
    if (alive_kick == NULL) {
        print_last_error("probe_kick_boxed failed");
        rc = 6;
        goto cleanup;
    }
    if (hams_alive_insert(hams, alive_kick) != 1) {
        print_last_error("hams_alive_insert(kick) failed");
        rc = 6;
        goto cleanup;
    }

    if (hams_start(hams) != 1) {
        print_last_error("hams_start failed");
        rc = 7;
        goto cleanup;
    }
    started = true;

    int manual_state = probe_manual_check(manual);
    if (manual_state != 1) {
        fprintf(stderr, "probe_manual_check expected 1, got %d\n", manual_state);
        rc = 8;
        goto cleanup;
    }

    if (probe_kick_kick(kick) != 1) {
        print_last_error("probe_kick_kick failed");
        rc = 8;
        goto cleanup;
    }

cleanup:
    if (started && hams_stop(hams) != 1) {
        print_last_error("hams_stop failed");
        rc = rc == 0 ? 9 : rc;
    }
    if (prometheus_registered && hams_deregister_prometheus(hams) != 1) {
        print_last_error("hams_deregister_prometheus failed");
        rc = rc == 0 ? 10 : rc;
    }
    if (kick != NULL && probe_kick_free(kick) != 1) {
        print_last_error("probe_kick_free failed");
        rc = rc == 0 ? 11 : rc;
    }
    if (manual != NULL && probe_manual_free(manual) != 1) {
        print_last_error("probe_manual_free failed");
        rc = rc == 0 ? 12 : rc;
    }
    if (hams_free(hams) != 1) {
        print_last_error("hams_free failed");
        rc = rc == 0 ? 13 : rc;
    }

    if (rc == 0) {
        printf("DONE\n");
    }
    return rc;
}
