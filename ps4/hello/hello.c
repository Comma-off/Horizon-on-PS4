// The smallest app that can show something: a notification, then it waits to be closed. It uses
// only OpenOrbis, so if it starts and the smoke test doesn't, the package is right and the fault
// is in our program.
#include <orbis/libkernel.h>
#include <string.h>

int main(void) {
    OrbisNotificationRequest request;
    memset(&request, 0, sizeof(request));
    request.type = NotificationRequest;
    request.targetId = -1;
    strcpy(request.message, "Hello from Horizon-on-PS4: packaging works");
    sceKernelSendNotificationRequest(0, &request, sizeof(request), 0);
    // Returning from main is reported as a crash.
    for (;;) sceKernelUsleep(1000000);
}
