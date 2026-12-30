/**
 * That an alarm began, or that it is over. Published by the alarms service on _alarm/notice, not retained, and sent on as it is to webhooks and brokers. It can come twice: id and state together tell a repeat.
 */
export interface AlarmNotice {
  /**
   * The alarm. Its beginning and its end have the same.
   */
  id: number;
  state: "began" | "ended";
  /**
   * The first level of the tree the alarm is from.
   */
  site: string;
  about: "tag" | "device" | "service";
  /**
   * The tag's topic, the device's name or the service.
   */
  subject: string;
  severity: "info" | "warning" | "critical";
  /**
   * What is wrong, in words.
   */
  message: string;
  /**
   * What the tag was when it began. Absent for a device or a service.
   */
  value?: {
    [k: string]: unknown;
  };
  unit?: string;
  /**
   * By the clock of the device, for an alarm about a tag.
   */
  began_at: string;
  /**
   * Absent while it is on.
   */
  ended_at?: string;
  /**
   * Why it ended, when it is not simply over: the rule was deleted, for example.
   */
  end_reason?: string;
  /**
   * It began while nobody could be told, and is told of now because it is still on.
   */
  late: boolean;
}
