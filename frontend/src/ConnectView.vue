<script setup lang="ts">
import { t, locale } from './i18n';
import { ref, nextTick, onMounted, onBeforeUnmount, computed } from 'vue';
import {
  ArrowRight,
  Check,
  ChevronRight,
  Server,
  KeyRound,
  ShieldCheck,
  UserRound,
  UsersRound,
  Sun,
  Moon,
  Eye,
  EyeOff,
  LoaderCircle,
  ArrowLeft,
} from '@lucide/vue';
import logo from '../../assets/pinedock.svg';
import lake from './illustrations/lake.svg';
import moon from './illustrations/moon.svg';
import LanguageSwitch from './LanguageSwitch.vue';
import { command, type State, type Space, spaceTitle } from './drive';
const props = defineProps<{ state: State }>();
const emit = defineEmits<{ done: []; close: [] }>();
const night = defineModel<boolean>('night', { required: true });
type RecordItem = { display: string; username: string; host: string; port: number; reference: string };
const step = ref(0),
  error = ref(''),
  warning = ref(''),
  busy = ref(false),
  shown = ref(false);
const profile = ref({ ...props.state.last }),
  channels = ref(props.state.channels);
const policy = props.state.channelPolicy;
const saved = ref<RecordItem[]>([]),
  reference = ref(props.state.reference ?? '');
const secret = ref(''),
  otp = ref(''),
  build = ref(0);
const spaces = ref<Space[]>([]),
  ids = ref<string[]>([]),
  write = ref(false);
const mayWrite = computed(() => spaces.value.some((s) => s.writable && ids.value.includes(s.id)));
const host = ref<HTMLInputElement>(),
  user = ref<HTMLInputElement>(),
  password = ref<HTMLInputElement>();
let complete = false;
async function run(task: () => Promise<void>) {
  if (busy.value) return;
  error.value = '';
  busy.value = true;
  try {
    await task();
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}
function discover() {
  return run(async () => {
    const info = await command<{ profiles: RecordItem[] }>('drive_profiles');
    saved.value = info.profiles;
  });
}
function manual() {
  reference.value = '';
  saved.value = [];
  profile.value = { host: '', port: 6690, username: '', server_name: '' };
  error.value = '';
  nextTick(() => host.value?.focus());
}
function verify(record?: RecordItem) {
  return run(async () => {
    const target = record?.reference ?? reference.value;
    const p = profile.value;
    if (!Number.isInteger(channels.value) || channels.value < policy.min || channels.value > policy.max)
      throw t('常规连接数应在 3 到 16 之间。');
    const checked = await command<State['last'] & { build: number }>(
      'connection_check',
      target ? { reference: target } : { host: p.host, port: p.port, server_name: p.server_name },
    );
    reference.value = target;
    build.value = checked.build;
    profile.value = {
      host: checked.host,
      port: checked.port,
      server_name: checked.server_name,
      username: checked.username || p.username,
    };
    shown.value = false;
    step.value = 1;
    await nextTick();
    (profile.value.username ? password : user).value?.focus();
  });
}
function signIn() {
  return run(async () => {
    const task = command<{ spaces: Space[]; warning?: string }>('authorize', {
      username: profile.value.username,
      password: secret.value,
      otp: otp.value,
      channels: channels.value,
    });
    secret.value = '';
    otp.value = '';
    shown.value = false;
    const result = await task;
    warning.value = result.warning ?? '';
    spaces.value = result.spaces;
    ids.value = spaces.value.filter((s) => s.selected).map((s) => s.id);
    if (!ids.value.length && spaces.value.length === 1) ids.value = [spaces.value[0].id];
    write.value = false;
    step.value = 2;
  });
}
function enter() {
  return run(async () => {
    const primary = ids.value.includes(props.state.space) ? props.state.space : ids.value[0];
    await command('choose_spaces', {
      ids: ids.value,
      primary,
      readOnly: !write.value || !mayWrite.value,
    });
    complete = true;
    emit('done');
  });
}
function back() {
  secret.value = '';
  otp.value = '';
  step.value = 0;
  error.value = '';
  void command('cancel_login').catch(() => {});
}
onMounted(() => host.value?.focus());
onBeforeUnmount(() => {
  secret.value = '';
  otp.value = '';
  if (!complete) void command('cancel_login').catch(() => {});
});
</script>
<template>
  <div class="app onboarding" :class="{ night }">
    <div class="onboarding-bar">
      <div><img :src="logo" alt="" />PineDock</div>
      <div>
        <LanguageSwitch /><button
          class="icon"
          :aria-label="night ? t('浅色模式') : t('深色模式')"
          @click="night = !night"
        >
          <Sun v-if="night" /><Moon v-else />
        </button>
      </div>
    </div>
    <div class="setup-wrap">
      <div class="setup-card">
        <section class="scene">
          <div class="art"><img :src="night ? moon : lake" alt="" /></div>
          <div class="scene-info">
            <h1>{{ t('连接群晖 Drive') }}</h1>
            <p>{{ t('把个人文件和团队文件夹放在一起。打开文件时，才下载到本机。') }}</p>
            <ol>
              <li
                v-for="(line, i) in [t('验证服务器'), t('登录账号'), t('选择空间')]"
                :key="i"
                :aria-current="step === i ? 'step' : undefined"
                :class="{ done: step > i }"
              >
                <i
                  ><Check v-if="step > i" /><template v-else>{{ i + 1 }}</template></i
                >{{ line }}
              </li>
            </ol>
          </div>
        </section>
        <section class="onboarding-content">
          <template v-if="step === 0">
            <div class="account-line">
              <div class="setup-avatar"><Server /></div>
              <div>
                <h2>{{ t('连接服务器') }}</h2>
                <p>{{ t('使用 Synology Drive 的直连地址。') }}</p>
              </div>
            </div>
            <form @submit.prevent="verify()" autocomplete="off">
              <div v-if="reference" class="record">
                <strong>{{ profile.username }} · {{ profile.host }}</strong
                ><button type="button" @click="manual">{{ t('手动输入') }}</button>
              </div>
              <div v-else class="two">
                <label
                  >{{ t('域名或 IP')
                  }}<span class="setup-input"
                    ><input
                      ref="host"
                      v-model.trim="profile.host"
                      required
                      placeholder="nas.example.com"
                      spellcheck="false" /></span
                ></label>
                <label
                  >{{ t('端口')
                  }}<span class="setup-input"
                    ><input
                      type="number"
                      required
                      min="1"
                      max="65535"
                      v-model.number="profile.port" /></span
                ></label>
              </div>
              <details class="advanced">
                <summary><ChevronRight />{{ t('高级设置') }}</summary>
                <div class="two">
                  <label v-if="!reference"
                    >{{ t('证书域名')
                    }}<span class="setup-input"
                      ><input
                        v-model.trim="profile.server_name"
                        :placeholder="t('默认与主机名一致')" /></span
                  ></label>
                  <label
                    >{{ t('常规连接数')
                    }}<span class="setup-input"
                      ><input
                        type="number"
                        required
                        :min="policy.min"
                        :max="policy.max"
                        v-model.number="channels" /></span
                  ></label>
                </div>
                <p>
                  {{
                    t(
                      '所有空间共享连接。可设为 {0}–{1}，默认 {2}，为目录请求预留 {3} 个连接。',
                      policy.min,
                      policy.max,
                      policy.default,
                      policy.reserved,
                    )
                  }}
                </p>
              </details>
              <button class="btn primary" :disabled="busy">
                <LoaderCircle v-if="busy" class="rotating" />{{ t('下一步') }}<ArrowRight />
              </button>
              <button
                class="btn"
                v-if="state.canImport && !saved.length && !reference"
                type="button"
                :disabled="busy"
                @click="discover"
              >
                {{ t('从本机 Synology Drive 导入连接') }}
              </button>
              <div class="space-list" v-if="saved.length && !reference">
                <button
                  v-for="record in saved"
                  class="record"
                  type="button"
                  :disabled="busy"
                  :key="record.reference"
                  @click="verify(record)"
                >
                  <span
                    >{{ record.display }} · {{ record.username }}<small>{{ record.host }}</small></span
                  ><ChevronRight />
                </button>
              </div>
            </form>
          </template>
          <template v-if="step === 1">
            <div class="account-line">
              <div class="setup-avatar"><KeyRound /></div>
              <div class="account-copy">
                <h2>{{ t('登录账号') }}</h2>
                <strong class="cut">{{ profile.host }} · {{ profile.port }}</strong>
              </div>
            </div>
            <div class="setup-ok">
              <ShieldCheck />{{ t('已验证 TLS 证书')
              }}<span v-if="build"> · Drive Server {{ build }}</span>
            </div>
            <form @submit.prevent="signIn" autocomplete="off">
              <label
                >{{ t('用户名')
                }}<span class="setup-input"
                  ><input
                    ref="user"
                    required
                    v-model.trim="profile.username"
                    :readonly="!!reference"
                    autocomplete="username"
                    spellcheck="false" /></span
              ></label>
              <label
                >{{ t('密码')
                }}<span class="setup-input"
                  ><input
                    ref="password"
                    required
                    v-model="secret"
                    :type="shown ? 'text' : 'password'"
                    autocomplete="current-password" /><button
                    class="icon"
                    type="button"
                    :title="shown ? t('隐藏密码') : t('显示密码')"
                    @click="shown = !shown"
                  >
                    <component :is="shown ? EyeOff : Eye" /></button></span
              ></label>
              <label
                >{{ t('动态验证码')
                }}<span class="setup-input"
                  ><input
                    type="password"
                    v-model.trim="otp"
                    autocomplete="one-time-code"
                    :placeholder="t('已启用两步验证时填写')" /></span
              ></label>
              <p>{{ t('密码和验证码仅用于本次登录。') }}</p>
              <div class="setup-actions">
                <button class="btn" type="button" @click="back" :disabled="busy">
                  <ArrowLeft />{{ t('返回') }}</button
                ><button class="btn primary" :disabled="busy">
                  <LoaderCircle v-if="busy" class="rotating" />{{ t('登录') }}<ArrowRight />
                </button>
              </div>
            </form>
          </template>
          <template v-if="step === 2">
            <div>
              <h2>{{ t('选择空间') }}</h2>
              <p>{{ t('可以多选。之后可为每个空间添加独立的挂载目录。') }}</p>
            </div>
            <form @submit.prevent="enter">
              <div v-if="warning" role="alert" class="setup-error">{{ warning }}</div>
              <div class="space-list">
                <label
                  class="space-option"
                  v-for="s in spaces"
                  :key="s.id"
                  :class="{ picked: ids.includes(s.id) }"
                >
                  <input type="checkbox" v-model="ids" :value="s.id" />
                  <component :is="s.personal ? UserRound : UsersRound" />
                  <span
                    ><bdi>{{ spaceTitle(s) }}</bdi
                    ><small
                      >{{ s.personal ? t('个人空间') : t('团队文件夹') }} ·
                      {{ s.writable ? t('可读写') : t('只读') }}</small
                    ></span
                  >
                </label>
              </div>
              <label class="grant"
                ><input type="checkbox" v-model="write" :disabled="!mayWrite" />{{
                  t('允许上传和双向同步')
                }}</label
              >
              <p>
                {{
                  write && mayWrite
                    ? t('写入前还会显示变更预览，请逐项核对。')
                    : t('本次以只读方式连接。文件管理器挂载始终只读。')
                }}
              </p>
              <div class="setup-actions">
                <button type="button" class="btn" :disabled="busy" @click="back">{{ t('返回') }}</button>
                <button class="btn primary" :disabled="busy || !ids.length">
                  <LoaderCircle v-if="busy" class="rotating" />{{ t('进入文件库') }}<ArrowRight />
                </button>
              </div>
            </form>
          </template>
          <div v-if="error" role="alert" class="setup-error">{{ error }}</div>
          <button
            v-if="state.hasSaved || state.demo"
            class="setup-out"
            :disabled="busy"
            @click="emit('close')"
          >
            {{ t('返回文件库') }}
          </button>
        </section>
      </div>
    </div>
  </div>
</template>

<style scoped>
.onboarding {
  background: var(--bar);
  overflow: auto;
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.onboarding-bar,
.onboarding-bar > div,
.account-line,
.setup-ok,
.setup-file,
.setup-actions,
.setup-note,
.setup-input,
.setup-out,
li,
summary {
  display: flex;
  align-items: center;
}
.onboarding-bar {
  justify-content: space-between;
  padding: 22px 32px 0;
}
.onboarding-bar > div {
  gap: 11px;
  font-size: 20px;
  font-weight: 700;
  letter-spacing: -0.6px;
}
.onboarding-bar img {
  width: 34px;
  height: 34px;
}
.onboarding-bar span {
  font-size: 13px;
  font-weight: 500;
  color: var(--secondary);
  letter-spacing: 0;
  border-left: 1px solid var(--line);
  margin-left: 4px;
  padding-left: 14px;
}
.setup-wrap {
  margin: auto;
  width: min(902px, 100%);
  padding: 26px 24px 72px;
}
.setup-card {
  display: grid;
  grid-template-columns: 40% minmax(0, 1fr);
  overflow: hidden;
  border-radius: 24px;
  border: 1px solid var(--line);
  box-shadow: var(--shadow);
  background: var(--base);
}
.scene {
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  background: linear-gradient(176deg, #edfaf8, #d6f3f1);
  position: relative;
}
.night .scene {
  background: linear-gradient(160deg, #232745, #302c55);
}
.art {
  order: 2;
  display: flex;
  overflow: hidden;
  align-items: flex-end;
}
.art img {
  width: 100%;
  height: auto;
  mask-image: linear-gradient(transparent, black 36%);
}
.scene-info {
  padding: 44px 32px 0;
}
h1 {
  font-size: 26px;
  letter-spacing: -0.9px;
  line-height: 1.32;
}
p {
  color: var(--secondary);
  line-height: 1.75;
  font-size: 13px;
}
p svg {
  vertical-align: middle;
  margin-right: 7px;
  color: var(--accent);
}
.scene-info p {
  margin: 12px 0 26px;
}
ol {
  padding: 0;
  list-style: none;
  margin: 0;
  font-size: 13px;
  color: var(--secondary);
}
li {
  gap: 12px;
  padding: 9px 0;
  font-weight: 500;
}
li i {
  line-height: 1;
  font-style: normal;
  font-size: 12px;
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  border-radius: 50%;
  background: var(--base);
}
li.done {
  color: var(--good);
}
li.done i {
  background: var(--good);
  color: var(--base);
}
li svg {
  width: 14px;
}
.onboarding-content {
  min-width: 0;
  padding: 38px 42px;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 18px;
}
.account-line {
  gap: 13px;
}
.setup-avatar {
  background: var(--pressed);
  border-radius: 14px;
  height: 48px;
  width: 48px;
  display: grid;
  place-items: center;
  color: var(--accent);
  flex-shrink: 0;
}
.setup-avatar svg {
  width: 24px;
  height: 24px;
}
.account-copy {
  min-width: 0;
  flex: 1;
  font-size: 17px;
}
.account-copy small {
  margin-top: 2px;
}
.setup-ok {
  font-size: 12px;
  font-weight: 500;
  color: var(--good);
  gap: 6px;
}
.onboarding-content form {
  display: flex;
  flex-direction: column;
  gap: 16px;
}
.onboarding-content label {
  display: block;
  font-size: 13px;
  font-weight: 500;
}
label > span:not(.setup-input) {
  font-size: 12px;
  color: var(--muted);
  font-weight: 400;
}
.setup-input {
  margin-top: 7px;
  gap: 10px;
  border-radius: 10px;
  padding: 0 12px;
  height: 42px;
  border: 1px solid var(--line);
  color: var(--muted);
  background: var(--base);
}
.setup-input:focus-within {
  border-color: var(--accent);
  box-shadow: 0 0 0 3px var(--pressed);
}
.setup-input input {
  color: var(--fg);
  height: 100%;
  font-size: 14px;
}
.setup-input input::placeholder {
  font-size: 13px;
  color: var(--dim);
}
.setup-actions {
  gap: 11px;
}
.setup-actions .btn {
  height: 41px;
  flex: 1;
}
.setup-actions .primary {
  flex: 1.4;
}
h2 {
  font-size: 19px;
}
.good {
  color: var(--good);
}
.bad,
.setup-error {
  color: var(--warn);
}
.setup-note,
.setup-error,
.mount-point {
  font-size: 13px;
  line-height: 1.6;
  overflow-wrap: anywhere;
}
.mount-point {
  user-select: text;
}
.rotating {
  animation: rotate-onboarding 1s linear infinite;
}
@keyframes rotate-onboarding {
  to {
    transform: rotate(360deg);
  }
}
.setup-out {
  align-self: center;
  font-size: 13px;
  color: var(--secondary);
}
@media (max-width: 850px), (max-height: 670px) {
  .setup-wrap {
    padding: 14px 24px 24px;
  }
  .onboarding-content {
    padding: 23px 28px;
    gap: 13px;
  }
  .scene-info {
    padding: 28px 26px 0;
  }
  .onboarding-bar {
    padding: 12px 24px 0;
  }
  .scene-info p {
    margin-bottom: 14px;
  }
  li {
    padding: 6px 0;
  }
  .onboarding-content form {
    gap: 12px;
  }
  .art img {
    height: 135px;
  }
}
li[aria-current] {
  font-weight: 650;
  color: var(--fg);
}
li[aria-current] i {
  background: var(--brand);
  color: white;
}
.onboarding-content {
  min-height: 465px;
}
.onboarding-content .space-option,
.onboarding-content .grant,
.record {
  display: flex;
  gap: 12px;
  align-items: center;
  cursor: pointer;
}
.space-list {
  max-height: 225px;
  overflow: auto;
  display: grid;
  gap: 7px;
}
.space-option,
.record {
  padding: 11px 14px;
  background: var(--bar);
  border: 1px solid var(--line);
  border-radius: 12px;
  overflow-wrap: anywhere;
  text-align: left;
}
.space-option span,
.record span {
  min-width: 0;
  font-size: 14px;
}
.record {
  justify-content: space-between;
}
.record button {
  font-size: 12px;
  flex-shrink: 0;
  color: var(--accent);
}
.onboarding-content label.space-option span {
  font-size: 14px;
  color: var(--fg);
  font-weight: 600;
}
.space-option.picked {
  background: var(--tint);
  border-color: var(--accent);
}
.space-option svg {
  color: var(--accent);
}
.space-option small,
.record small {
  display: block;
  color: var(--secondary);
  font-weight: 400;
  font-size: 12px;
}
input[type='checkbox'] {
  width: 16px;
  height: 16px;
  flex-shrink: 0;
  margin: 0;
  accent-color: var(--brand);
}
.advanced summary {
  margin: 0;
  font-size: 13px;
  gap: 4px;
}
.advanced summary svg {
  width: 15px;
}
.advanced[open] summary svg {
  transform: rotate(90deg);
}
.advanced .two {
  margin: 14px 0 8px;
}
.account-copy strong {
  font-size: 13px;
  font-weight: 400;
  display: block;
  color: var(--secondary);
}
h2 {
  margin: 0;
}
.setup-input {
  min-width: 0;
}
.setup-input input {
  padding: 0;
}
.setup-actions .btn {
  white-space: nowrap;
}
@media (max-height: 670px) {
  .onboarding-content {
    min-height: 396px;
  }
  .space-list {
    max-height: 150px;
  }
  .setup-input {
    height: 36px;
  }
}
</style>
