#import <Cocoa/Cocoa.h>
#import <Sparkle/Sparkle.h>

// Sparkle and the eframe event loop both run on the main thread.
@interface LKUpdater : NSObject <SPUUpdaterDelegate>
@property(copy) void (^resume)(void);
@end

@implementation LKUpdater
- (BOOL)updater:(SPUUpdater *)updater shouldPostponeRelaunchForUpdate:(SUAppcastItem *)item
    untilInvokingBlock:(void (^)(void))installHandler {
    // Ask the next UI frame to check the live queue before releasing Sparkle.
    self.resume = installHandler;
    return YES;
}
@end

static LKUpdater *delegate;
static SPUStandardUpdaterController *controller;

void lk_start(void) {
    if (controller || ![NSBundle.mainBundle objectForInfoDictionaryKey:@"SUFeedURL"]) return;
    delegate = [LKUpdater new];
    controller = [[SPUStandardUpdaterController alloc] initWithStartingUpdater:NO
            updaterDelegate:delegate userDriverDelegate:nil];
    NSError *error = nil;
    if (![controller.updater startUpdater:&error]) {
        NSLog(@"LudoKeep updater unavailable (%ld): %@", (long)error.code, error.localizedDescription);
        controller = nil;
        return;
    }
    NSMenu *menu = NSApp.mainMenu.itemArray.firstObject.submenu;
    if (menu.numberOfItems) {
        NSMenuItem *check = [menu insertItemWithTitle:@"Check for Updates…"
                action:@selector(checkForUpdates:) keyEquivalent:@"" atIndex:1];
        check.target = controller;
    }
}

bool lk_pending(void) { return delegate.resume != nil; }
void lk_resume(void) {
    void (^resume)(void) = delegate.resume;
    delegate.resume = nil;
    if (resume) resume();
}
bool lk_available(void) { return controller != nil; }
bool lk_can_check(void) { return controller.updater.canCheckForUpdates; }
void lk_check(void) { [controller checkForUpdates:nil]; }
bool lk_automatic(void) { return controller.updater.automaticallyChecksForUpdates; }
void lk_set_automatic(bool value) { controller.updater.automaticallyChecksForUpdates = value; }

bool lk_menu_ready(void) {
    if (!controller) return false;
    NSMenu *menu = NSApp.mainMenu.itemArray.firstObject.submenu;
    NSMenuItem *check = [menu itemWithTitle:@"Check for Updates…"];
    return check.target == controller && check.action == @selector(checkForUpdates:);
}
