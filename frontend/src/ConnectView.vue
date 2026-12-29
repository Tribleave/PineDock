<script setup lang="ts">
import { t } from './i18n';
import { ref, nextTick, onMounted, onBeforeUnmount, computed } from 'vue';
import {
  ArrowRight,
  Check,
  ExternalLink,
  Power,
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
import FolderEditor from './FolderEditor.vue';
import FolderStart from './FolderStart.vue';
import { initialMappings, issue, isMount, writes } from './folders';
import { command, type State, type Space, type Link, type Mapping, spaceTitle } from './drive';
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
  reference = ref(props.state.canImport ? (props.state.reference ?? '') : '');
const remember = ref(!!props.state.remembered && !!props.state.canRemember);
const secret = ref(''),
  otp = ref(''),
  otpRequired = ref(false),
  manualCode = ref(false),
  rejected = ref(false),
  otpInput = ref<HTMLInputElement>(),
  build = ref(0);
const spaces = ref<Space[]>([]),
  ids = ref<string[]>([]),
  previous = ref<Link[]>([]),
  rows = ref<Mapping[]>([]),
  editing = ref(false),
  started = ref(false);
const selected = computed(() =>
  ids.value.map((id) => spaces.value.find((s) => s.id === id)!).filter(Boolean),
);
const invalid = computed(() => issue(rows.value, selected.value, props.state.mountpoint));
const submitText = computed(() =>
  rows.value.some((l) => l.mode === 'lazy')
    ? t('按需挂载')
    : rows.value.some(isMount)
      ? t('挂载并进入')
      : t('进入文件库'),
);
function configureFolders() {
  if (busy.value) return;
  const keep = previous.value.filter((l) => !rows.value.some((r) => r.space === l.space));
  rows.value = initialMappings(selected.value, [...rows.value, ...keep], !props.state.mountReason);
  editing.value = false;
  step.value = 3;
  error.value = '';
}
const about = ref<HTMLDetailsElement>();
function dismissAbout(event: Event) {
  if (about.value?.open && !about.value.contains(event.target as Node)) about.value.open = false;
}
function closeAbout() {
  if (!about.value?.open) return;
  about.value.open = false;
  about.value.querySelector('summary')?.focus();
}
function releases() {
  closeAbout();
  return run(async () => {
    await command('open_releases');
  });
}
const host = ref<HTMLInputElement>(),
  proceed = ref<HTMLButtonElement>(),
  user = ref<HTMLInputElement>(),
  password = ref<HTMLInputElement>();
let complete = false;
let checkedAt = 0;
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
async function discover(openSingle = false) {
  await run(async () => {
    const info = await command<{ profiles: RecordItem[] }>('drive_profiles');
    saved.value = info.profiles;
  });
  if (openSingle && saved.value.length === 1) await verify(saved.value[0]);
}
function manual() {
  reference.value = '';
  remember.value = false;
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
    if (target !== props.state.reference && target) remember.value = false;
    reference.value = target;
    checkedAt = performance.now();
    build.value = checked.build;
    profile.value = {
      host: checked.host,
      port: checked.port,
      server_name: checked.server_name,
      username: checked.username || p.username,
    };
    shown.value = false;
    manualCode.value = rejected.value = otpRequired.value = false;
    step.value = 1;
    await nextTick();
    (profile.value.username ? password : user).value?.focus();
  });
}
function signIn() {
  return run(async () => {
    // The daemon expires the verified endpoint after five minutes. Refresh
    // only the original imported record, without sending credentials twice.
    if (!otpRequired.value && reference.value && performance.now() - checkedAt > 240_000) {
      await command('connection_check', { reference: reference.value });
      checkedAt = performance.now();
    }
    const verifying = otpRequired.value;
    if ((verifying || manualCode.value) && !otp.value) throw t('请输入动态验证码。');
    const task = command<
      | { otpRequired: true; invalidOtp: boolean }
      | { spaces: Space[]; warning?: string; savedFolders?: Link[] }
    >(
      'authorize',
      verifying
        ? { otp: otp.value }
        : {
            username: profile.value.username,
            password: secret.value,
            ...(manualCode.value ? { otp: otp.value } : {}),
            channels: channels.value,
          },
    );
    secret.value = '';
    otp.value = '';
    shown.value = false;
    const result = await task.catch((e) => {
      rejected.value =
        !String(e).includes(t('账号或密码不正确')) && /\(Drive 0x[0-9a-f]+\)/i.test(String(e));
      otpRequired.value = false;
      throw e;
    });
    manualCode.value = rejected.value = false;
    if ('otpRequired' in result) {
      otpRequired.value = true;
      if (result.invalidOtp) error.value = t('验证码不正确');
      await nextTick();
      otpInput.value?.focus();
      return;
    }
    otpRequired.value = false;
    warning.value = result.warning ?? '';
    spaces.value = result.spaces;
    ids.value = spaces.value.filter((s) => s.selected).map((s) => s.id);
    if (!ids.value.length && spaces.value.length === 1) ids.value = [spaces.value[0].id];
    previous.value = result.savedFolders || [];
    rows.value = [];
    step.value = 2;
  });
}
function browseFirst() {
  rows.value = initialMappings(selected.value, [], false);
  editing.value = false;
  return enter();
}
function enter() {
  if (editing.value || invalid.value || started.value) return;
  return run(async () => {
    const primary = ids.value.includes(props.state.space) ? props.state.space : ids.value[0];
    await command('choose_spaces', {
      ids: ids.value,
      primary,
      remember: remember.value,
      readOnly: !rows.value.some(writes),
      folders: rows.value,
    });
    complete = true;
    if (rows.value.some(isMount)) started.value = true;
    else emit('done');
  });
}
function back() {
  if (busy.value) return;
  secret.value = '';
  otp.value = '';
  if (manualCode.value) {
    manualCode.value = false;
    error.value = '';
    return;
  }
  if (otpRequired.value) {
    otpRequired.value = false;
    void verify();
    return;
  }
  step.value = 0;
  error.value = '';
  void command('cancel_login').catch(() => {});
}
onMounted(() => {
  if (props.state.importDrive && props.state.canImport) void discover(true);
  else if (reference.value) proceed.value?.focus();
  else host.value?.focus();
  document.addEventListener('pointerdown', dismissAbout);
  document.addEventListener('focusin', dismissAbout);
});
onBeforeUnmount(() => {
  document.removeEventListener('pointerdown', dismissAbout);
  document.removeEventListener('focusin', dismissAbout);
  secret.value = '';
  otp.value = '';
  if (!complete) void command('cancel_login').catch(() => {});
});
</script>
<template>
  <div class="app onboarding" :class="{ night }">
    <FolderStart v-if="started" @done="emit('done')" />
    <div class="onboarding-bar" :inert="!!started">
      <details class="about" ref="about" @keydown.esc.prevent="closeAbout">
        <summary :title="t('关于 PineDock')" :aria-label="t('关于 PineDock')">
          <img :src="logo" alt="" /><span>PineDock</span
          ><small class="version">{{ state.update.current }}</small>
        </summary>
        <div class="about-panel">
          <strong>PineDock {{ state.update.current }}</strong>
          <button type="button" @click="releases" :disabled="busy">
            {{ t('GitHub 发布页') }}<ExternalLink />
          </button>
          <button
            v-if="state.background && !state.demo"
            type="button"
            :disabled="busy"
            @click="
              closeAbout();
              run(async () => {
                await command('quit_background');
              });
            "
          >
            {{ t('退出 PineDock') }}<Power />
          </button>
        </div>
      </details>
      <div class="appearance">
        <LanguageSwitch />
        <button
          class="theme-toggle"
          type="button"
          :aria-pressed="night"
          :aria-label="night ? t('浅色模式') : t('深色模式')"
          :title="night ? t('浅色模式') : t('深色模式')"
          @click="night = !night"
        >
          <component :is="night ? Sun : Moon" />
        </button>
      </div>
    </div>
    <div class="setup-wrap" :inert="!!started" :class="{ 'folder-setup': step === 3 }">
      <div class="setup-card" :data-step="step">
        <section class="scene">
          <div class="art"><img :src="night ? moon : lake" alt="" /></div>
          <div class="scene-info">
            <h1>{{ t('连接群晖 Drive') }}</h1>
            <ol>
              <li
                :aria-label="line"
                v-for="(line, i) in [t('验证服务器'), t('登录账号'), t('选择空间'), t('设置文件夹')]"
                :key="i"
                :aria-current="step === i ? 'step' : undefined"
                :class="{ done: step > i }"
              >
                <i
                  ><Check v-if="step > i" /><template v-else>{{ i + 1 }}</template></i
                ><span>{{ line }}</span>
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
                    >{{ t('常规连接数') }} · {{ policy.min }}–{{ policy.max
                    }}<span class="setup-input"
                      ><input
                        type="number"
                        required
                        :min="policy.min"
                        :max="policy.max"
                        v-model.number="channels" /></span
                  ></label>
                </div>
              </details>
              <button ref="proceed" class="btn primary" :disabled="busy">
                <LoaderCircle v-if="busy" class="rotating" />{{ t('下一步') }}<ArrowRight />
              </button>
              <button
                class="btn"
                v-if="state.canImport && !saved.length && !reference"
                type="button"
                :disabled="busy"
                @click="discover()"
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
                <h2>{{ otpRequired ? t('两步验证') : t('登录账号') }}</h2>
                <strong class="cut">{{ profile.host }} · {{ profile.port }}</strong>
              </div>
            </div>
            <div class="setup-ok">
              <ShieldCheck /><span
                >{{ t('已验证 TLS 证书')
                }}<template v-if="build"> · Drive Server {{ build }}</template></span
              >
            </div>
            <form
              class="signin-form"
              @submit.prevent="signIn"
              @keydown.esc.prevent="back"
              autocomplete="off"
            >
              <template v-if="!otpRequired">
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
                  v-if="state.canRemember"
                  class="session-choice"
                  :title="t('登录会话保存在系统密钥环')"
                >
                  <input v-model="remember" type="checkbox" />
                  <Check v-if="remember" aria-hidden="true" />
                  {{ t('保持登录') }}
                </label>
              </template>
              <button
                v-if="rejected && !manualCode"
                type="button"
                class="manual-code"
                @click="
                  manualCode = true;
                  error = '';
                  password?.focus();
                "
              >
                {{ t('使用动态验证码登录') }}
              </button>
              <label v-if="otpRequired || manualCode"
                >{{ t('动态验证码') }}
                <span class="setup-input">
                  <input
                    ref="otpInput"
                    required
                    type="password"
                    inputmode="numeric"
                    v-model.trim="otp"
                    autocomplete="one-time-code"
                  />
                </span>
              </label>
              <div class="setup-actions">
                <button class="btn" type="button" @click="back" :disabled="busy">
                  <ArrowLeft />{{ t('返回') }}</button
                ><button class="btn primary" :disabled="busy">
                  <LoaderCircle v-if="busy" class="rotating" />{{ otpRequired ? t('验证') : t('登录')
                  }}<ArrowRight />
                </button>
              </div>
            </form>
          </template>
          <template v-if="step === 2">
            <h2>{{ t('选择空间') }}</h2>
            <form @submit.prevent="configureFolders">
              <div v-if="warning" role="alert" class="setup-error">{{ warning }}</div>
              <div class="space-list">
                <label
                  class="space-option"
                  :title="s.writable ? t('可读写') : t('只读')"
                  v-for="s in spaces"
                  :key="s.id"
                  :class="{ picked: ids.includes(s.id) }"
                >
                  <input type="checkbox" v-model="ids" :value="s.id" />
                  <component :is="s.personal ? UserRound : UsersRound" />
                  <span
                    ><bdi>{{ spaceTitle(s) }}</bdi
                    ><small
                      >{{ s.personal ? t('个人空间') : t('团队文件夹')
                      }}<template v-if="!s.writable"> · {{ t('只读') }}</template></small
                    ></span
                  >
                </label>
              </div>
              <div class="setup-actions space-actions">
                <button type="button" class="btn" :disabled="busy" @click="back">{{ t('返回') }}</button>
                <button
                  v-if="!previous.length"
                  type="button"
                  class="btn browse-first"
                  :disabled="busy || !ids.length"
                  @click="browseFirst"
                >
                  {{ t('先浏览') }}
                </button>
                <button class="btn primary" :disabled="busy || !ids.length">
                  {{ t('设置文件夹') }}<ArrowRight />
                </button>
              </div>
            </form>
          </template>
          <template v-if="step === 3">
            <h2>{{ t('设置文件夹') }}</h2>
            <FolderEditor
              v-model="rows"
              :spaces="selected"
              :point="state.mountpoint"
              setup
              :mountable="!state.mountReason"
              :busy="busy"
              @editing="editing = $event"
            />
            <div v-if="invalid" role="alert" class="setup-error">{{ invalid }}</div>
            <div class="setup-actions">
              <button
                type="button"
                class="btn"
                :disabled="busy"
                @click="
                  step = 2;
                  error = '';
                "
              >
                {{ t('返回') }}
              </button>
              <button
                type="button"
                class="btn primary"
                :disabled="busy || !!invalid || editing"
                @click="enter"
              >
                <LoaderCircle v-if="busy" class="rotating" />{{ submitText }}<ArrowRight />
              </button>
            </div>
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
.appearance,
.account-line,
.setup-ok,
.setup-actions,
.setup-input,
.setup-out,
li,
summary {
  display: flex;
  align-items: center;
}
.onboarding-bar {
  flex: none;
  justify-content: space-between;
  padding: 18px 28px 0;
  gap: 12px;
}
.about {
  position: relative;
}
.about summary {
  margin: 0;
  padding: 6px;
  border-radius: 12px;
  gap: 11px;
  color: var(--fg);
  font-size: 20px;
  font-weight: 700;
  letter-spacing: -0.6px;
  list-style: none;
}
.about .version {
  font-size: 12px;
  font-weight: 500;
  letter-spacing: 0;
  color: var(--secondary);
}
@media (max-width: 480px) {
  .about .version {
    display: none;
  }
}
summary::-webkit-details-marker {
  display: none;
}
.about img {
  width: 34px;
  height: 34px;
}
.about-panel {
  position: absolute;
  left: 0;
  top: calc(100% + 6px);
  z-index: 2;
  padding: 16px;
  background: var(--base);
  border: 1px solid var(--line);
  border-radius: 14px;
  box-shadow: var(--shadow);
  width: min(208px, calc(100vw - 24px));
}
.about-panel button {
  padding: 10px 0 0;
  font-size: 13px;
  color: var(--accent);
}
.about-panel svg {
  width: 15px;
}
.appearance {
  gap: 10px;
}
.theme-toggle {
  width: 40px;
  height: 40px;
  justify-content: center;
  background: var(--base);
  color: var(--secondary);
  border: 1px solid var(--line);
  border-radius: 12px;
}
.theme-toggle svg {
  width: 20px;
  height: 20px;
  pointer-events: none;
}
.about summary:hover,
.about[open] summary,
.theme-toggle:hover {
  background: var(--pressed);
  color: var(--accent);
}

.setup-wrap {
  margin: auto;
  flex: none;
  width: min(930px, 100%);
  padding: 24px 24px 68px;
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

ol {
  padding: 0;
  list-style: none;
  margin: 26px 0 0;
  font-size: 14px;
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
  gap: 20px;
  min-height: 444px;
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
.manual-code {
  font-size: 13px;
  color: var(--accent);
  align-self: flex-start;
}
.setup-actions {
  gap: 11px;
}
.setup-actions .btn {
  height: 44px;
  flex: 1;
}
.space-actions .btn {
  min-width: 0;
  padding-inline: 8px;
  white-space: normal;
}
.setup-actions .primary {
  flex: 1.4;
}
h2 {
  font-size: 22px;
}
.setup-error {
  color: var(--warn);
  font-size: 13px;
  line-height: 1.6;
  overflow-wrap: anywhere;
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

li[aria-current] {
  font-weight: 650;
  color: var(--fg);
}
li[aria-current] i {
  background: var(--brand);
  color: white;
}
.onboarding-content .space-option,
.record {
  display: flex;
  gap: 12px;
  align-items: center;
  cursor: pointer;
}
.space-list {
  max-height: 256px;
  overflow: auto;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 10px;
}
.space-option,
.record {
  padding: 13px 16px;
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
  white-space: normal;
}
.record button {
  font-size: 12px;
  flex-shrink: 0;
  color: var(--accent);
}
.onboarding-content label.space-option span {
  font-size: 15px;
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
  font-size: 13px;
  margin-top: 2px;
}
input[type='checkbox'] {
  width: 18px;
  height: 18px;
  flex-shrink: 0;
  margin: 0;
  accent-color: var(--brand);
}
.signin-form label.session-choice {
  position: relative;
  display: inline-flex;
  align-self: flex-start;
  align-items: center;
  min-height: 28px;
  margin-block: -4px;
  gap: 8px;
  cursor: pointer;
  color: var(--secondary);
}
.session-choice input[type='checkbox'] {
  appearance: none;
  width: 16px;
  height: 16px;
  padding: 0;
  border: 1.5px solid var(--dim);
  border-radius: 4px;
  cursor: inherit;
}
.session-choice:hover input {
  border-color: var(--accent);
}
.session-choice input:checked {
  background: var(--brand);
  border-color: var(--brand);
}
.session-choice input:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
}
.session-choice svg {
  position: absolute;
  inset-inline-start: 2px;
  width: 12px;
  height: 12px;
  color: white;
  stroke-width: 3;
  pointer-events: none;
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
  white-space: normal;
  overflow-wrap: anywhere;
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
.onboarding-content .btn {
  min-height: 42px;
  height: auto;
  padding-block: 10px;
  font-size: 14px;
  white-space: normal;
}
.setup-actions .btn {
  white-space: nowrap;
}
.advanced .two {
  grid-template-columns: minmax(0, 1fr) 136px;
}
.advanced label:only-child {
  grid-column: 1 / -1;
}
.advanced summary {
  width: fit-content;
}
.space-option:focus-within,
.record:hover {
  border-color: var(--accent);
}
.space-option:hover {
  background: var(--pressed);
}
@media (max-width: 920px), (max-width: 1080px) and (max-aspect-ratio: 1/1) {
  .setup-wrap {
    width: min(618px, 100%);
    padding: 22px 22px 54px;
  }
  .setup-card {
    grid-template-columns: minmax(0, 1fr);
  }
  .scene {
    display: block;
  }
  .scene-info {
    position: relative;
    padding: 0;
  }
  h1 {
    display: flex;
    align-items: center;
    height: 100px;
    width: 56%;
    padding-left: 34px;
    text-wrap: balance;
  }
  .art {
    position: absolute;
    top: 0;
    right: 0;
    height: 100px;
    width: 58%;
    justify-content: flex-end;
  }
  .art img {
    height: 100%;
    width: auto;
    flex: none;
    mask-image: linear-gradient(to right, transparent 0%, #000 45%);
  }
  ol {
    display: flex;
    margin: 0;
    justify-content: space-between;
    align-items: center;
    padding: 16px 34px;
    background: var(--base);
    border-bottom: 1px solid var(--line);
  }
  li {
    display: flex;
    padding: 0;
    gap: 8px;
    flex: 1;
  }
  li:not(:last-child)::after {
    content: '';
    flex: 1;
    height: 1px;
    background: var(--line);
    margin: 0 14px 0 6px;
  }
  li:last-child {
    flex: none;
  }
  li i {
    flex: none;
    background: var(--bar);
  }
  li.done i {
    background: var(--good);
    color: var(--base);
  }
  .onboarding-content {
    padding: 24px 34px 28px;
    min-height: 0;
  }
}
@media (max-height: 780px) {
  .onboarding-bar {
    padding: 10px 20px 0;
  }
  .setup-wrap {
    padding-block: 16px 28px;
  }
  .onboarding-content {
    padding-block: 24px;
    gap: 16px;
  }
}
@media (max-height: 780px) and (max-width: 920px) {
  .art,
  h1 {
    display: none;
  }
  ol {
    padding-block: 16px;
  }
}
@media (max-height: 660px) {
  .onboarding-bar {
    padding-top: 6px;
  }
  .setup-wrap {
    padding-block: 10px 16px;
  }
  .onboarding-content {
    padding-block: 16px;
    min-height: 0;
    gap: 12px;
  }
  .onboarding-content form {
    gap: 12px;
  }
  .space-list {
    max-height: 166px;
  }
  .space-option {
    padding-block: 10px;
  }
  .setup-input {
    margin-top: 4px;
  }
}
@media (max-width: 560px) {
  .onboarding-bar {
    padding-inline: 12px;
  }
  .setup-wrap {
    padding-inline: 12px;
  }
  .onboarding-content,
  ol {
    padding-inline: 20px;
  }
  li:not([aria-current]) span {
    display: none;
  }
  h1 {
    padding-left: 20px;
  }
}
@media (max-width: 480px) {
  .art,
  h1,
  li span {
    display: none;
  }
  .setup-card {
    border-radius: 18px;
  }
  li:not(:last-child)::after {
    margin: 0 8px 0 0;
  }
  .setup-wrap {
    width: 100%;
    padding-block: 14px 28px;
  }
  .onboarding-bar {
    padding-top: 10px;
    gap: 8px;
  }
  .appearance {
    gap: 8px;
  }
  .onboarding-content {
    padding: 20px 16px;
    gap: 16px;
  }
  ol {
    padding: 16px;
  }
  .two,
  .advanced .two {
    grid-template-columns: minmax(0, 1fr);
  }
  .record {
    flex-wrap: wrap;
  }
  .record strong,
  .record span {
    min-width: 0;
    flex: 1 1 135px;
  }
  .space-option small,
  .record small {
    white-space: normal;
  }
  .onboarding-content .space-option {
    gap: 8px;
    padding: 11px;
  }
  .setup-actions .btn {
    padding-inline: 10px;
    white-space: normal;
  }
}
@media (max-width: 370px) {
  .setup-wrap,
  .onboarding-bar {
    padding-inline: 8px;
  }
  .onboarding-content {
    padding-inline: 12px;
  }
  .setup-avatar {
    display: none;
  }
  .setup-actions {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 8px;
  }
  .setup-actions .primary {
    grid-row: 1;
  }
  .setup-actions .btn {
    height: auto;
  }
}
@media (max-width: 300px) {
  .about summary span,
  .space-option svg {
    display: none;
  }
  .setup-input {
    gap: 4px;
    padding-inline: 8px;
  }
  .setup-ok {
    align-items: flex-start;
  }
}

.folder-setup {
  width: min(980px, 100%);
}
@media (min-width: 921px) and (min-aspect-ratio: 1/1), (min-width: 1081px) {
  .folder-setup .setup-card {
    grid-template-columns: 32% minmax(0, 1fr);
  }
  .folder-setup .scene-info {
    padding: 34px 26px 16px;
  }
  .folder-setup .onboarding-content {
    padding: 28px 32px;
  }
  .folder-setup .scene h1 {
    font-size: 22px;
    overflow-wrap: anywhere;
  }
  .folder-setup .scene-info {
    position: sticky;
    top: 0;
  }
}
@media (max-width: 920px) {
  .folder-setup .scene .art,
  .folder-setup .scene h1 {
    display: none;
  }
  .folder-setup .scene-info {
    display: block;
  }
  .folder-setup .onboarding-content {
    padding-block: 22px;
  }
  li:not([aria-current]) span {
    display: none;
  }
}
/* Keep the controls the same size in a short desktop tile. */
@media (min-width: 481px) and (max-height: 590px) {
  .setup-wrap {
    padding-block: 6px 10px;
  }
  ol {
    padding-block: 8px;
  }
  .onboarding-content,
  .folder-setup .onboarding-content {
    padding-block: 12px;
    gap: 10px;
  }
  .signin-form {
    --label-width: 8.5em;
    --field-gap: 10px;
  }
  .signin-form:lang(zh) {
    --label-width: 5.5em;
  }
  .signin-form label:not(.session-choice) {
    display: grid;
    grid-template-columns: var(--label-width) minmax(0, 1fr);
    align-items: center;
    column-gap: var(--field-gap);
  }
  .signin-form .session-choice {
    margin-inline-start: calc(var(--label-width) + var(--field-gap));
  }
  .signin-form .setup-input {
    margin-top: 0;
  }
}
/* Scroll only the mappings when they outgrow the space above the buttons. */
@media (min-width: 481px) and (min-height: 440px) {
  .folder-setup {
    display: flex;
    flex-direction: column;
    flex-shrink: 1;
    min-height: 0;
  }
  .folder-setup .onboarding-content {
    min-height: 0;
  }
  .folder-setup .folder-editor {
    overflow-y: auto;
  }
}
@media (min-width: 481px) and (max-width: 920px) and (max-height: 590px) {
  /* The active step already names this screen. */
  .folder-setup .onboarding-content > h2 {
    display: none;
  }
}
@media (max-width: 330px) {
  .folder-setup .setup-actions {
    flex-wrap: wrap;
  }
  .folder-setup .setup-actions .btn {
    flex: 1 1 100%;
  }
}
</style>
