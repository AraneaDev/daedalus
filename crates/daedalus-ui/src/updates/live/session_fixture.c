// A test-only Linux peer. Its executable name, parent, signal disposition and
// Unix socket credentials must all be real for the desktop's /proc checks.
#include <assert.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

static void worker(void) {
    struct sockaddr_un address = {.sun_family = AF_UNIX, .sun_path = "socket"};
    int listener = socket(AF_UNIX, SOCK_STREAM, 0);
    unlink(address.sun_path);
    assert(bind(listener, (struct sockaddr *)&address, sizeof address) == 0);
    assert(listen(listener, 4) == 0);
    for (;;) {
        int client = accept(listener, NULL, NULL);
        assert(client >= 0);
        // The Rust test supplies the two framed responses for this image.
        FILE *responses = fopen(VERSION, "rb");
        assert(responses);
        char bytes[8192];
        size_t length = fread(bytes, 1, sizeof bytes, responses);
        fclose(responses);
        assert(length && length < sizeof bytes);
        if (read(client, bytes + length, sizeof bytes - length) > 0) {
            send(client, bytes, length, MSG_NOSIGNAL);
            while (read(client, bytes, sizeof bytes) > 0) {}
        }
        close(client);
    }
}

static void caught(int signal) { (void)signal; }

int main(int argc, char **argv) {
    assert(argc == 2);
    if (!strcmp(argv[1], "--live-capabilities")) {
        puts("{\"version\":\"" VERSION "\",\"protocol\":3,\"max_sessions\":8,\"batch_size\":2}");
        return 0;
    }
    if (!strcmp(argv[1], "--live-worker")) {
        worker();
        return 1;
    }
    assert(!strcmp(argv[1], "--live-runner"));
    sigset_t signals;
    sigemptyset(&signals);
    sigaddset(&signals, SIGUSR2);
    sigaddset(&signals, SIGTERM);
    assert(sigprocmask(SIG_BLOCK, &signals, NULL) == 0);
    signal(SIGUSR2, caught);
    pid_t parent = getpid();
    for (;;) {
        pid_t child = fork();
        assert(child >= 0);
        if (!child) {
            assert(prctl(PR_SET_PDEATHSIG, SIGKILL) == 0);
            if (getppid() == parent)
                execl("portable/daedalusd", "daedalusd", "--live-worker", NULL);
            _exit(1);
        }
        int event;
        assert(sigwait(&signals, &event) == 0);
        kill(child, SIGKILL);
        assert(waitpid(child, NULL, 0) == child);
        if (event == SIGTERM) return 0;
    }
}
