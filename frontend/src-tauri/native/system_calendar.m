#import <EventKit/EventKit.h>
#import <Foundation/Foundation.h>
#include <stdlib.h>
#include <string.h>

typedef void (*CalendarAccessCallback)(void *, bool);

void graphite_calendar_request_access(void *context, CalendarAccessCallback callback) {
    @autoreleasepool {
        EKEventStore *store = [[EKEventStore alloc] init];
        [store requestFullAccessToEventsWithCompletion:^(BOOL granted, NSError *error) {
            // Retain the store until the permission request finishes.
            (void)store;
            callback(context, granted && error == nil);
        }];
    }
}

static char *encode_json(id value) {
    NSData *data = [NSJSONSerialization dataWithJSONObject:value options:0 error:NULL];
    if (data == nil) return NULL;
    char *out = malloc(data.length + 1);
    if (out == NULL) return NULL;
    memcpy(out, data.bytes, data.length);
    out[data.length] = '\0';
    return out;
}

static bool can_read(void) {
    return [EKEventStore authorizationStatusForEntityType:EKEntityTypeEvent] == EKAuthorizationStatusFullAccess;
}

char *graphite_calendar_list(void) {
    @autoreleasepool {
        if (!can_read()) return NULL;
        EKEventStore *store = [[EKEventStore alloc] init];
        NSMutableArray *result = [NSMutableArray array];
        for (EKCalendar *calendar in [store calendarsForEntityType:EKEntityTypeEvent]) {
            if (calendar.calendarIdentifier.length == 0 || calendar.type == EKCalendarTypeBirthday) continue;
            [result addObject:@{
                @"id": calendar.calendarIdentifier,
                @"name": calendar.title ?: @"Calendar",
                @"account": calendar.source.title ?: @""
            }];
        }
        return encode_json(result);
    }
}

static NSString *email_for(EKParticipant *person) {
    NSURL *address = person.URL;
    if ([address.scheme.lowercaseString isEqual:@"mailto"]) {
        return address.resourceSpecifier.stringByRemovingPercentEncoding ?: @"";
    }
    return @"";
}

static NSString *response_status(EKParticipantStatus status) {
    switch (status) {
        case EKParticipantStatusAccepted: return @"accepted";
        case EKParticipantStatusDeclined: return @"declined";
        case EKParticipantStatusTentative: return @"tentative";
        default: return @"needsAction";
    }
}

char *graphite_calendar_events(const char *calendar_id, double from, double until) {
    @autoreleasepool {
        if (!can_read()) return NULL;
        EKEventStore *store = [[EKEventStore alloc] init];
        NSString *identifier = [NSString stringWithUTF8String:calendar_id];
        EKCalendar *calendar = [store calendarWithIdentifier:identifier];
        if (calendar == nil) return encode_json(@{@"calendar_missing": @YES});

        NSDate *start = [NSDate dateWithTimeIntervalSince1970:from];
        NSDate *end = [NSDate dateWithTimeIntervalSince1970:until];
        NSPredicate *predicate = [store predicateForEventsWithStartDate:start endDate:end calendars:@[calendar]];
        NSISO8601DateFormatter *formatter = [[NSISO8601DateFormatter alloc] init];
        NSMutableArray *result = [NSMutableArray array];
        for (EKEvent *event in [store eventsMatchingPredicate:predicate]) {
            if (event.isAllDay || event.status == EKEventStatusCanceled || event.calendarItemIdentifier.length == 0) continue;
            NSMutableArray *attendees = [NSMutableArray array];
            for (EKParticipant *person in event.attendees) {
                NSString *email = email_for(person);
                if (email.length == 0 && person.name.length == 0 && !person.isCurrentUser) continue;
                [attendees addObject:@{
                    @"email": email,
                    @"displayName": person.name ?: @"",
                    @"responseStatus": response_status(person.participantStatus),
                    @"self": @(person.isCurrentUser),
                    @"organizer": @(event.organizer != nil && [person isEqual:event.organizer]),
                    @"resource": @(person.participantType == EKParticipantTypeResource
                        || person.participantType == EKParticipantTypeRoom)
                }];
            }
            NSString *identifier = event.calendarItemIdentifier;
            if (event.occurrenceDate != nil) {
                identifier = [identifier stringByAppendingFormat:@"_%.0f", event.occurrenceDate.timeIntervalSince1970];
            }
            [result addObject:@{
                @"id": identifier,
                @"summary": event.title ?: @"",
                @"start": @{@"dateTime": [formatter stringFromDate:event.startDate]},
                @"end": @{@"dateTime": [formatter stringFromDate:event.endDate]},
                @"location": event.location ?: @"",
                @"description": event.notes ?: @"",
                @"htmlLink": event.URL.absoluteString ?: @"",
                @"organizer": @{@"email": email_for(event.organizer)},
                @"attendees": attendees
            }];
        }
        return encode_json(result);
    }
}

void graphite_calendar_free(char *value) { free(value); }
