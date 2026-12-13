#define _POSIX_C_SOURCE 200809L

#include <arpa/inet.h>
#include <netinet/in.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#ifdef HAVE_CONFIG_H
#include <config.h>
#endif

#include <hams.h>

static _Atomic int g_log_count = 0;
static _Atomic int g_prometheus_free_count = 0;
static _Atomic int g_custom_freed = 0;

struct CustomState {
    _Atomic int healthy;
};

static int32_t c_custom_check(const void *state) {
    const struct CustomState *st = (const struct CustomState *)state;
    return atomic_load(&st->healthy) ? 1 : 0;
}

static void c_custom_free_state(void *state) {
    if (state != NULL) {
        free(state);
        atomic_fetch_add(&g_custom_freed, 1);
    }
}

static bool c_log_enabled(struct ExternCMetadata logdata) {
    (void)logdata;
    return true;
}

static void c_log_log(const struct ExternCRecord *logdata) {
    if (logdata == NULL) {
        return;
    }

    atomic_fetch_add(&g_log_count, 1);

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
    if (ptr != NULL) {
        free(ptr);
        atomic_fetch_add(&g_prometheus_free_count, 1);
    }
}

static void sleep_ms(long ms) {
    struct timespec ts;
    ts.tv_sec = ms / 1000;
    ts.tv_nsec = (ms % 1000) * 1000000L;
    nanosleep(&ts, NULL);
}

static int http_get_once(uint16_t port, const char *path, int *out_status, char *resp_buf, size_t resp_cap) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) {
        return -1;
    }

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons(port);
    if (inet_pton(AF_INET, "127.0.0.1", &addr.sin_addr) != 1) {
        close(fd);
        return -1;
    }

    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) {
        close(fd);
        return -1;
    }

    char req[256];
    int req_len = snprintf(
        req,
        sizeof(req),
        "GET %s HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        path);
    if (req_len <= 0 || (size_t)req_len >= sizeof(req)) {
        close(fd);
        return -1;
    }

    size_t sent = 0;
    while (sent < (size_t)req_len) {
        ssize_t n = send(fd, req + sent, (size_t)req_len - sent, 0);
        if (n <= 0) {
            close(fd);
            return -1;
        }
        sent += (size_t)n;
    }

    size_t total = 0;
    while (total + 1 < resp_cap) {
        ssize_t n = recv(fd, resp_buf + total, resp_cap - 1 - total, 0);
        if (n <= 0) {
            break;
        }
        total += (size_t)n;
    }
    resp_buf[total] = '\0';
    close(fd);

    if (sscanf(resp_buf, "HTTP/%*d.%*d %d", out_status) != 1) {
        return -1;
    }
    return 0;
}

static int http_get_with_retry(uint16_t port, const char *path, int *out_status, char *resp_buf, size_t resp_cap) {
    for (int attempt = 0; attempt < 60; attempt++) {
        if (http_get_once(port, path, out_status, resp_buf, resp_cap) == 0) {
            return 0;
        }
        sleep_ms(50);
    }
    return -1;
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

    // Verify FFI last-error forwarding on an invalid socket address.
    struct Hams *invalid = hams_new("bad-addr", "0.1.0", "not-a-valid-address");
    if (invalid != NULL) {
        fprintf(stderr, "expected hams_new to fail for invalid address\n");
        hams_free(invalid);
        return 2;
    }
    int err_len = hams_last_error_length();
    if (err_len <= 0) {
        fprintf(stderr, "expected non-empty FFI last error after invalid hams_new\n");
        return 2;
    }
    char *err_buf = (char *)malloc((size_t)err_len);
    if (err_buf == NULL || hams_last_error_message(err_buf, err_len) <= 0) {
        fprintf(stderr, "failed to read FFI last error message\n");
        free(err_buf);
        return 2;
    }
    printf("Captured expected FFI error: %s\n", err_buf);
    free(err_buf);
    hams_clear_last_error();
    if (hams_last_error_length() != 0) {
        fprintf(stderr, "expected hams_clear_last_error to reset length to 0\n");
        return 2;
    }

    struct Hams *hams = hams_new("sample-c", "0.1.0", "127.0.0.1:0");
    if (hams == NULL) {
        print_last_error("hams_new failed");
        return 2;
    }
    if (hams_bound_port(hams) != 0 || hams_is_draining(hams) != 0) {
        fprintf(stderr, "expected stopped HaMS to have bound_port=0 and is_draining=0\n");
        hams_free(hams);
        return 2;
    }

    int rc = 0;
    struct Manual *manual = NULL;
    struct Kick *kick = NULL;
    struct CustomProbe *custom = NULL;
    struct CustomState *custom_state = (struct CustomState *)malloc(sizeof(struct CustomState));
    if (custom_state == NULL) {
        hams_free(hams);
        return 2;
    }
    atomic_init(&custom_state->healthy, 1);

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
    if (hams_ready_insert_with_options(hams, ready_manual, 2000, 0) != 1) {
        print_last_error("hams_ready_insert_with_options(manual) failed");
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

    if (probe_kick_kick(kick) != 1) {
        print_last_error("probe_kick_kick failed");
        rc = 6;
        goto cleanup;
    }

    custom = probe_custom_new("c_custom", c_custom_check, c_custom_free_state, custom_state);
    if (custom == NULL) {
        free(custom_state);
        print_last_error("probe_custom_new failed");
        rc = 6;
        goto cleanup;
    }
    BoxedHealthProbe *alive_custom = probe_custom_boxed(custom);
    if (alive_custom == NULL) {
        print_last_error("probe_custom_boxed failed");
        rc = 6;
        goto cleanup;
    }
    if (hams_alive_insert(hams, alive_custom) != 1) {
        print_last_error("hams_alive_insert(custom) failed");
        rc = 6;
        goto cleanup;
    }
    // Free handle early: HaMS retains shared Arc ownership, so destructor must not run yet.
    if (probe_custom_free(custom) != 1) {
        print_last_error("probe_custom_free failed");
        custom = NULL;
        rc = 6;
        goto cleanup;
    }
    custom = NULL;
    if (atomic_load(&g_custom_freed) != 0) {
        fprintf(stderr, "expected custom state destructor NOT to run while probe is registered\n");
        rc = 6;
        goto cleanup;
    }

    if (hams_start(hams) != 1) {
        print_last_error("hams_start failed");
        rc = 7;
        goto cleanup;
    }
    started = true;

    int bound_port = hams_bound_port(hams);
    if (bound_port <= 0 || bound_port > 65535) {
        fprintf(stderr, "hams_bound_port expected valid port, got %d\n", bound_port);
        rc = 7;
        goto cleanup;
    }
    uint16_t port = (uint16_t)bound_port;

    char resp[32768];
    int status = 0;

    if (http_get_with_retry(port, "/hams/alive", &status, resp, sizeof(resp)) != 0 || status != 200) {
        fprintf(stderr, "GET /hams/alive expected 200, got %d\n", status);
        rc = 8;
        goto cleanup;
    }

    if (http_get_with_retry(port, "/hams/alive_verbose", &status, resp, sizeof(resp)) != 0 || status != 200) {
        fprintf(stderr, "GET /hams/alive_verbose expected 200, got %d\n", status);
        rc = 8;
        goto cleanup;
    }
    if (strstr(resp, "\"duration_ms\":") == NULL || strstr(resp, "\"c_custom\"") == NULL) {
        fprintf(stderr, "GET /hams/alive_verbose missing duration_ms or c_custom: %s\n", resp);
        rc = 8;
        goto cleanup;
    }

    if (http_get_with_retry(port, "/hams/ready", &status, resp, sizeof(resp)) != 0 || status != 200) {
        fprintf(stderr, "GET /hams/ready expected 200, got %d\n", status);
        rc = 8;
        goto cleanup;
    }

    if (http_get_with_retry(port, "/hams/startup", &status, resp, sizeof(resp)) != 0 || status != 200) {
        fprintf(stderr, "GET /hams/startup expected 200, got %d\n", status);
        rc = 8;
        goto cleanup;
    }

    if (http_get_with_retry(port, "/hams/metrics", &status, resp, sizeof(resp)) != 0 || status != 200) {
        fprintf(stderr, "GET /hams/metrics expected 200, got %d\n", status);
        rc = 8;
        goto cleanup;
    }
    if (strstr(resp, "hams_draining 0") == NULL) {
        fprintf(stderr, "GET /hams/metrics missing built-in 'hams_draining 0': %s\n", resp);
        rc = 8;
        goto cleanup;
    }
    if (strstr(resp, "hams_probe_status{tier=\"alive\",probe=\"c_custom\"} 1") == NULL) {
        fprintf(stderr, "GET /hams/metrics missing built-in 'hams_probe_status' for c_custom: %s\n", resp);
        rc = 8;
        goto cleanup;
    }
    if (strstr(resp, "sample_c_up 1") == NULL) {
        fprintf(stderr, "GET /hams/metrics missing custom metric 'sample_c_up 1'\n");
        rc = 8;
        goto cleanup;
    }
    if (atomic_load(&g_prometheus_free_count) < 1) {
        fprintf(stderr, "expected c_prometheus_free to be invoked at least once\n");
        rc = 8;
        goto cleanup;
    }

    // Disabling the manual probe must flip /hams/alive to 503.
    if (probe_manual_disable(manual) != 1 || probe_manual_check(manual) != 0) {
        print_last_error("probe_manual_disable failed");
        rc = 8;
        goto cleanup;
    }
    if (http_get_with_retry(port, "/hams/alive", &status, resp, sizeof(resp)) != 0 || status != 503) {
        fprintf(stderr, "GET /hams/alive after disable expected 503, got %d\n", status);
        rc = 8;
        goto cleanup;
    }

    // Toggling back on restores 200.
    if (probe_manual_toggle(manual) != 1 || probe_manual_check(manual) != 1) {
        print_last_error("probe_manual_toggle failed");
        rc = 8;
        goto cleanup;
    }
    if (probe_kick_kick(kick) != 1) {
        print_last_error("probe_kick_kick failed");
        rc = 8;
        goto cleanup;
    }
    if (http_get_with_retry(port, "/hams/alive", &status, resp, sizeof(resp)) != 0 || status != 200) {
        fprintf(stderr, "GET /hams/alive after toggle expected 200, got %d\n", status);
        rc = 8;
        goto cleanup;
    }

    // Custom probe failure flips /hams/alive to 503 and recovers to 200.
    atomic_store(&custom_state->healthy, 0);
    if (http_get_with_retry(port, "/hams/alive", &status, resp, sizeof(resp)) != 0 || status != 503) {
        fprintf(stderr, "GET /hams/alive with unhealthy custom probe expected 503, got %d\n", status);
        rc = 8;
        goto cleanup;
    }
    atomic_store(&custom_state->healthy, 1);
    if (http_get_with_retry(port, "/hams/alive", &status, resp, sizeof(resp)) != 0 || status != 200) {
        fprintf(stderr, "GET /hams/alive after custom probe recovery expected 200, got %d\n", status);
        rc = 8;
        goto cleanup;
    }

    // Kubernetes preStop (/hams/shutdown) enters Draining: /hams/ready -> 503, /hams/alive -> 200.
    if (http_get_with_retry(port, "/hams/shutdown", &status, resp, sizeof(resp)) != 0 || status != 200) {
        fprintf(stderr, "GET /hams/shutdown expected 200, got %d\n", status);
        rc = 8;
        goto cleanup;
    }
    if (hams_is_draining(hams) != 1) {
        fprintf(stderr, "expected hams_is_draining == 1 after /hams/shutdown\n");
        rc = 8;
        goto cleanup;
    }
    if (http_get_with_retry(port, "/hams/ready", &status, resp, sizeof(resp)) != 0 || status != 503) {
        fprintf(stderr, "GET /hams/ready while draining expected 503, got %d\n", status);
        rc = 8;
        goto cleanup;
    }
    if (http_get_with_retry(port, "/hams/alive", &status, resp, sizeof(resp)) != 0 || status != 200) {
        fprintf(stderr, "GET /hams/alive while draining expected 200, got %d\n", status);
        rc = 8;
        goto cleanup;
    }

cleanup:
    if (started && hams_stop(hams) != 1) {
        print_last_error("hams_stop failed");
        rc = rc == 0 ? 9 : rc;
    }
    if (rc == 0 && (hams_bound_port(hams) != 0 || hams_is_draining(hams) != 0)) {
        fprintf(stderr, "expected bound_port=0 and is_draining=0 after hams_stop\n");
        rc = 9;
    }
    if (prometheus_registered && hams_deregister_prometheus(hams) != 1) {
        print_last_error("hams_deregister_prometheus failed");
        rc = rc == 0 ? 10 : rc;
    }
    if (custom != NULL && probe_custom_free(custom) != 1) {
        print_last_error("probe_custom_free failed");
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

    if (rc == 0 && atomic_load(&g_custom_freed) != 1) {
        fprintf(stderr, "expected c_custom_free_state to run once after hams_free, got %d\n",
                atomic_load(&g_custom_freed));
        rc = 13;
    }

    if (rc == 0 && atomic_load(&g_log_count) < 1) {
        fprintf(stderr, "expected ffi-log2 to forward at least one log record\n");
        rc = 14;
    }

    if (rc == 0) {
        printf("DONE (forwarded %d logs, freed %d prometheus buffers)\n",
               atomic_load(&g_log_count),
               atomic_load(&g_prometheus_free_count));
    }
    return rc;
}
